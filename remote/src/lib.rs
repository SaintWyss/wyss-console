//! The link between a phone and the Wyss Console of one computer, over iroh (QUIC, end-to-end
//! encrypted, each side identified by its public key). One request and one answer per stream.
#[cfg(target_os = "android")]
mod android;
pub mod client;
#[cfg(feature = "server")]
pub mod daemon;
#[cfg(feature = "server")]
mod inbox;
#[cfg(feature = "server")]
pub mod store;
#[cfg(feature = "server")]
pub mod update;

use iroh::EndpointId;

/// Requests of a linked phone.
pub const LINK: &[u8] = b"wyss-console/1";
/// The one request a phone that is not linked may make, while a code is on screen.
pub const PAIR: &[u8] = b"wyss-console-pair/1";
pub const MAX_REQUEST: usize = 64 * 1024;
/// The host's own frame limit.
pub const MAX_ANSWER: usize = 1024 * 1024;
pub const CODE_SECONDS: u64 = 120;
/// Why the computer closed the connection.
pub const NOT_LINKED: u32 = 1;

pub const SECRET: usize = 32;
const PREFIX: &str = "WYSS1";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 || !text.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; N];
    for (slot, pair) in out.iter_mut().zip(text.chunks(2)) {
        *slot = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// What the QR carries: which computer, and the proof that the phone saw its screen. Upper case
/// letters and digits only, the compact alphabet of a QR.
pub fn encode_code(id: EndpointId, secret: &[u8; SECRET]) -> String {
    format!("{PREFIX}{}{}", hex(id.as_bytes()), hex(secret))
}

pub fn decode_code(text: &str) -> Option<(EndpointId, [u8; SECRET])> {
    let text: String = text.split_whitespace().collect::<String>().to_ascii_uppercase();
    let body = text.strip_prefix(PREFIX).filter(|b| b.is_ascii() && b.len() == (32 + SECRET) * 2)?;
    let (id, secret) = body.split_at(64);
    Some((EndpointId::from_bytes(&unhex(id)?).ok()?, unhex(secret)?))
}

/// A name another device sent: one short line, nothing that can redraw a screen.
pub fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(40)
        .collect();
    let name = name.trim();
    if name.is_empty() { "Celular".into() } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_round_trips_and_a_damaged_one_is_refused() {
        let id = iroh::SecretKey::generate().public();
        let code = encode_code(id, &[7; SECRET]);
        assert_eq!(decode_code(&code), Some((id, [7; SECRET])));
        assert_eq!(decode_code(&format!(" {}\n{} ", &code[..40], code[40..].to_lowercase())), Some((id, [7; SECRET])));
        for bad in ["", "WYSS1", &code[1..], &code[..code.len() - 1], &format!("{code}0"), &code.replace("WYSS1", "WYSS2"), &format!("{}é", &code[..code.len() - 2])] {
            assert_eq!(decode_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(clean_name("  Moto\u{202e} G\n\x1b[2J "), "Moto G[2J");
        assert_eq!(clean_name("\n"), "Celular");
        assert_eq!(clean_name(&"a".repeat(99)).len(), 40);
    }
}
