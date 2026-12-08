//! Contact status and relation values.
//!
//! Research: `docs/src/prepare/line-api.md` §5.5 (`Contact`).

use crate::macros::open_i32_enum;

open_i32_enum! {
    /// `Contact.status`.
    pub enum ContactStatus {
        /// `UNSPECIFIED`.
        Unspecified = 0,
        /// `FRIEND`.
        Friend = 1,
        /// `FRIEND_BLOCKED`.
        FriendBlocked = 2,
        /// `RECOMMEND`.
        Recommend = 3,
        /// `RECOMMEND_BLOCKED`.
        RecommendBlocked = 4,
        /// `DELETED`.
        Deleted = 5,
        /// `DELETED_BLOCKED`.
        DeletedBlocked = 6,
    }
}

open_i32_enum! {
    /// `Contact.relation`.
    pub enum ContactRelation {
        /// `ONEWAY`.
        OneWay = 0,
        /// `BOTH`.
        Both = 1,
        /// `NOT_REGISTERED`.
        NotRegistered = 2,
    }
}
