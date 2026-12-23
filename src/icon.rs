//! The WhatsApp logo (assets/whatsapp.png), prepared by build.rs and
//! embedded in the exe as raw RGBA pixels.

pub const LOGO_512: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logo_512.rgba"));
pub const LOGO_64: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logo_64.rgba"));
pub const LOGO_32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logo_32.rgba"));

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_match() {
        assert_eq!(super::LOGO_512.len(), 512 * 512 * 4);
        assert_eq!(super::LOGO_64.len(), 64 * 64 * 4);
        assert_eq!(super::LOGO_32.len(), 32 * 32 * 4);
    }
}
