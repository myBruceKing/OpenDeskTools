#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteVendorButton {
    VolumeUp,
    VolumeDown,
    Back,
}

impl RemoteVendorButton {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::Back => "back",
        }
    }

    pub(super) fn from_key(virtual_key: u32, scan_code: u32) -> Option<Self> {
        // RC001's vendor keys can reach the hook without becoming WM_INPUT keys.
        // A hook has no device handle: this is a vendor-family fallback, not MAC attribution.
        if virtual_key != 0xff {
            return None;
        }
        match scan_code {
            0x30 => Some(Self::VolumeUp),
            0x2e => Some(Self::VolumeDown),
            0x6a => Some(Self::Back),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_rc001_vendor_key_pairs_are_decoded() {
        for (scan, expected) in [
            (0x30, RemoteVendorButton::VolumeUp),
            (0x2e, RemoteVendorButton::VolumeDown),
            (0x6a, RemoteVendorButton::Back),
        ] {
            assert_eq!(RemoteVendorButton::from_key(0xff, scan), Some(expected));
        }
        for key in [0xaf, 0xae, 0xad, 0x27, 0x5d, 0x5f, 0x74] {
            for scan in [0x30, 0x2e, 0x6a] {
                assert_eq!(RemoteVendorButton::from_key(key, scan), None);
            }
        }
        for scan in [0, 0x20, 0x5e, 0x130, 0x12e] {
            assert_eq!(RemoteVendorButton::from_key(0xff, scan), None);
        }
    }
}
