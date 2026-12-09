//! The unread badge: the `com.canonical.Unity.LauncherEntry` `Update` signal
//! (`linux-platform.md` §7.5). Plasma's task manager, Ubuntu Dock and Dash-to-Dock show it;
//! nothing on a wlroots desktop does, so the tray carries the unread state there.

use std::collections::HashMap;

use zbus::{Connection, Variant};

/// Object path of the signal; any stable path works, the receiver matches `app_uri`.
pub const PATH: &str = "/com/canonical/unity/launcherentry/1";

/// Interface of the signal.
pub const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

/// Name of the signal.
pub const MEMBER: &str = "Update";

/// Shows `unread` on the launcher entry of our `.desktop` file, and hides the count at 0.
pub async fn update(connection: &Connection, unread: u64) -> zbus::Result<()> {
    let app_uri = format!("application://{}.desktop", line_ipc::APP_ID);
    let properties = HashMap::from([
        (
            "count",
            Variant::from(i64::try_from(unread).unwrap_or(i64::MAX)),
        ),
        ("count-visible", Variant::from(unread > 0)),
    ]);
    connection
        .emit_signal(
            None::<&str>,
            PATH,
            INTERFACE,
            MEMBER,
            &(app_uri, properties),
        )
        .await
}
