//! Interpreter-independent compatibility profiles.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub minor: u8,
    pub unicode: &'static str,
}

impl Profile {
    pub fn for_python(major: u8, minor: u8) -> Option<Self> {
        let unicode = match (major, minor) {
            (3, 11) => "14.0.0",
            (3, 12) => "15.0.0",
            (3, 13) => "15.1.0",
            (3, 14) => "16.0.0",
            (3, 15) => "17.0.0",
            _ => return None,
        };
        Some(Self { minor, unicode })
    }
}

#[test]
fn supported_versions_only() {
    for minor in 11..=15 {
        assert_eq!(Profile::for_python(3, minor).unwrap().minor, minor);
    }
    for (major, minor) in [(3, 10), (3, 16), (4, 11)] {
        assert!(Profile::for_python(major, minor).is_none());
    }
}
