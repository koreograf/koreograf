pub fn encode(bytes: impl AsRef<[u8]>) -> String {
    let bytes = bytes.as_ref();
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(digit(byte >> 4)));
        out.push(char::from(digit(byte & 0x0f)));
    }
    out
}

pub fn decode(text: &str) -> Result<Vec<u8>, ()> {
    if !text.len().is_multiple_of(2) {
        return Err(());
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    for &[high, low] in text.as_bytes().as_chunks::<2>().0 {
        if !high.is_ascii_hexdigit() || !low.is_ascii_hexdigit() {
            return Err(());
        }
        out.push((value(high).ok_or(())? << 4) | value(low).ok_or(())?);
    }
    Ok(out)
}

fn digit(value: u8) -> u8 {
    match value {
        0..=9 => b'0' + value,
        _ => b'a' + value - 10,
    }
}

fn value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_round_trips() {
        assert_eq!(encode([]), "");
        assert_eq!(decode(""), Ok(Vec::new()));
    }

    #[test]
    fn odd_length_is_rejected() {
        assert!(decode("abc").is_err());
        assert!(decode("a").is_err());
    }

    #[test]
    fn a_plus_sign_is_rejected() {
        assert!(decode("+1").is_err());
        assert!(decode("1+").is_err());
    }

    #[test]
    fn non_hex_characters_are_rejected() {
        assert!(decode("zz").is_err());
        assert!(decode("0g").is_err());
        assert!(decode("  ").is_err());
    }

    #[test]
    fn upper_and_lower_case_decode_to_the_same_bytes() {
        assert_eq!(decode("FF"), Ok(vec![0xff]));
        assert_eq!(decode("ff"), Ok(vec![0xff]));
        assert_eq!(encode([0xff]), "ff");
    }

    #[test]
    fn thirty_two_bytes_round_trip() {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        let text = encode(bytes);
        assert_eq!(text.len(), 64);
        assert_eq!(decode(&text), Ok(bytes.to_vec()));
    }
}
