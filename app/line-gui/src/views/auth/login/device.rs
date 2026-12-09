//! The device types a login can claim, with their labels and hints.

use line_core::DeviceKind;

use crate::strings;

/// Device types in the order the radio group lists them.
pub const DEVICES: [DeviceKind; 3] = [
    DeviceKind::DesktopWin,
    DeviceKind::IosIpad,
    DeviceKind::AndroidSecondary,
];

pub fn device_id(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => "device-desktopwin",
        DeviceKind::IosIpad => "device-iosipad",
        DeviceKind::AndroidSecondary => "device-androidsecondary",
    }
}

pub fn device_label(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => strings::DEVICE_DESKTOPWIN,
        DeviceKind::IosIpad => strings::DEVICE_IOSIPAD,
        DeviceKind::AndroidSecondary => strings::DEVICE_ANDROIDSECONDARY,
    }
}

pub fn device_hint(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => strings::DEVICE_DESKTOPWIN_HINT,
        DeviceKind::IosIpad => strings::DEVICE_IOSIPAD_HINT,
        DeviceKind::AndroidSecondary => strings::DEVICE_ANDROIDSECONDARY_HINT,
    }
}
