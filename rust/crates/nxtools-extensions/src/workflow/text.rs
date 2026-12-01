use super::{MAX_LIST_ITEMS, MAX_TEXT_BYTES, WorkflowErrorCode as Code};

pub(super) fn concat(text: &str, other: &str, separator: &str) -> Result<String, Code> {
    let len = text.len() + other.len() + separator.len();
    if len > MAX_TEXT_BYTES {
        return Err(Code::TextTooLarge);
    }
    let mut output = String::with_capacity(len);
    output.push_str(text);
    output.push_str(separator);
    output.push_str(other);
    Ok(output)
}

pub(super) fn split(text: &str, separator: &str) -> Result<Vec<String>, Code> {
    let mut items = Vec::new();
    for item in text.split(separator) {
        if items.len() == MAX_LIST_ITEMS {
            return Err(Code::TooManyListItems);
        }
        items.push(item.to_owned());
    }
    Ok(items)
}

pub(super) fn join(items: &[String], separator: &str) -> Result<String, Code> {
    let len = items.iter().map(String::len).sum::<usize>()
        + separator.len() * items.len().saturating_sub(1);
    if len > MAX_TEXT_BYTES {
        return Err(Code::TextTooLarge);
    }
    Ok(items.join(separator))
}

pub(super) fn encode(text: &str) -> Result<String, Code> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(text.len());
    for byte in text.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if output.len() + if unreserved { 1 } else { 3 } > MAX_TEXT_BYTES {
            return Err(Code::TextTooLarge);
        }
        if unreserved {
            output.push(char::from(byte));
        } else {
            output.push('%');
            output.push(char::from(HEX[usize::from(byte >> 4)]));
            output.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
    Ok(output)
}

pub(super) fn decode(text: &str) -> Result<String, Code> {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let mut bytes = text.bytes();
    let mut output = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(hex).ok_or(Code::InvalidUrlEncoding)?;
            let low = bytes.next().and_then(hex).ok_or(Code::InvalidUrlEncoding)?;
            output.push((high << 4) | low);
        } else {
            output.push(byte);
        }
    }
    String::from_utf8(output).map_err(|_| Code::InvalidUrlEncoding)
}
