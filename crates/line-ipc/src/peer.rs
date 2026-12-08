//! `SO_PEERCRED` same-uid check (`linux-platform.md` §6.2: same-uid processes are inside the
//! trust boundary; everyone else is refused).

use std::io;

use tokio::net::UnixStream;

/// The peer is not us.
#[derive(Debug, thiserror::Error)]
pub enum PeerError {
    /// `SO_PEERCRED` could not be read.
    #[error("reading SO_PEERCRED failed: {0}")]
    Credentials(#[from] io::Error),
    /// The peer runs as another user.
    #[error("peer runs as uid {peer}, not {ours}")]
    ForeignUid {
        /// The peer's effective uid.
        peer: u32,
        /// Our effective uid.
        ours: u32,
    },
}

/// Accepts the peer only if it runs under our effective uid.
pub fn verify_same_uid(stream: &UnixStream) -> Result<(), PeerError> {
    let peer = stream.peer_cred()?.uid();
    // SAFETY: geteuid(2) has no preconditions and always succeeds.
    let ours = unsafe { libc::geteuid() };
    if peer == ours {
        Ok(())
    } else {
        Err(PeerError::ForeignUid { peer, ours })
    }
}
