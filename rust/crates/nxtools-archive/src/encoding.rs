use crate::{ArchiveError, NameEncoding, NameProvenance, Result};

/// ZIP-only heuristic. At most three strict decodes; existing central-directory admission
/// bounds raw bytes and decoded strings before this runs. Never inferred Unicode authority.
pub(crate) fn decode_zip(
    raw: &[u8],
    utf8: bool,
    extra: &[u8],
    selected: NameEncoding,
    candidate_budget: u64,
) -> Result<(String, NameProvenance)> {
    let decoded = decode(raw, utf8, extra, selected)?;
    if decoded.1 != NameProvenance::UncertainCp437 || raw.is_ascii() {
        return Ok(decoded);
    }
    // The fallback was already admitted by the original central-directory estimate.
    // Only two additional decoded strings can coexist, each at most 3x raw bytes.
    if (raw.len() as u64) * 6 > candidate_budget {
        return Err(ArchiveError::ResourceLimit);
    }
    let gbk_gb2312_only = is_gb2312_auto_bytes(raw);
    let mut candidate = None;
    for (page, decoder) in [
        (NameEncoding::Utf8, encoding_rs::UTF_8),
        (NameEncoding::Gbk, encoding_rs::GBK),
        (NameEncoding::ShiftJis, encoding_rs::SHIFT_JIS),
    ] {
        if page == NameEncoding::Gbk && !gbk_gb2312_only {
            continue;
        }
        let Some(name) = decoder.decode_without_bom_handling_and_without_replacement(raw) else {
            continue;
        };
        let mut letters = 0usize;
        let mut latin_non_ascii = 0usize;
        let mut han_count = 0usize;
        let mut fullwidth_kana = 0usize;
        let plausible = name.chars().filter(|c| !c.is_ascii()).all(|c| {
            let han = is_han(c);
            let fw_kana = is_fullwidth_kana(c);
            let hw_kana = is_halfwidth_kana(c);
            let cjk_punct = is_cjk_punctuation(c);
            let latin_ext = is_latin_non_ascii(c);
            letters += usize::from(c.is_alphabetic());
            latin_non_ascii += usize::from(latin_ext);
            han_count += usize::from(han);
            fullwidth_kana += usize::from(fw_kana);
            match page {
                NameEncoding::Utf8 => c.is_alphabetic() || cjk_punct,
                NameEncoding::Gbk => han || cjk_punct,
                NameEncoding::ShiftJis => han || fw_kana || hw_kana || cjk_punct,
                _ => unreachable!("three fixed candidates"),
            }
        });
        // Each candidate must satisfy its own script evidence before entering contention.
        // - GBK auto detection is restricted to GB2312 double-high-byte pairs (Hanzi 0xB0..=0xF7
        //   or CJK punctuation 0xA1..=0xA9 with trail 0xA1..=0xFE), preventing CP437 European
        //   single-byte+ASCII names and Shift-JIS 0x81..=0x9F Kanji from matching GBK.
        // - Valid multi-byte UTF-8 with Latin diacritics (e.g. café/über/résumé/naïve) always
        //   enters contention so GBK cannot hijack unflagged short European UTF-8 names.
        // - Shift-JIS requires genuine full-width kana evidence (>= 2).
        let evidenced = match page {
            NameEncoding::Utf8 => latin_non_ascii >= 1 || letters >= 4 || han_count >= 1,
            NameEncoding::Gbk => han_count >= 1,
            NameEncoding::ShiftJis => fullwidth_kana >= 2,
            _ => unreachable!("three fixed candidates"),
        };
        if !plausible || !evidenced {
            continue;
        }
        if candidate.is_some() {
            return Ok(decoded);
        }
        candidate = Some((name.into_owned(), page));
    }
    Ok(candidate
        .map(|(name, page)| (name, NameProvenance::Heuristic(page)))
        .unwrap_or(decoded))
}

fn is_gb2312_auto_bytes(raw: &[u8]) -> bool {
    let mut index = 0usize;
    while index < raw.len() {
        let lead = raw[index];
        if lead < 0x80 {
            index += 1;
            continue;
        }
        let Some(&trail) = raw.get(index + 1) else {
            return false;
        };
        let valid_pair = (matches!(lead, 0xB0..=0xF7) || matches!(lead, 0xA1..=0xA9))
            && matches!(trail, 0xA1..=0xFE);
        if !valid_pair {
            return false;
        }
        index += 2;
    }
    true
}

fn is_latin_non_ascii(c: char) -> bool {
    matches!(
        c,
        '\u{00c0}'..='\u{00d6}' | '\u{00d8}'..='\u{00f6}' | '\u{00f8}'..='\u{017f}'
    )
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

fn is_fullwidth_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fa}' | '\u{30fc}')
}

fn is_halfwidth_kana(c: char) -> bool {
    matches!(c, '\u{ff66}'..='\u{ff9d}')
}

fn is_cjk_punctuation(c: char) -> bool {
    matches!(
        c,
        '\u{3000}'..='\u{303f}'
            | '\u{ff01}'..='\u{ff5e}'
            | '\u{2014}'
            | '\u{2018}'..='\u{2019}'
            | '\u{201c}'..='\u{201d}'
            | '\u{2026}'
            | '\u{00b7}'
    )
}

pub(crate) fn decode(
    raw: &[u8],
    utf8: bool,
    extra: &[u8],
    selected: NameEncoding,
) -> Result<(String, NameProvenance)> {
    if utf8 {
        return Ok((
            std::str::from_utf8(raw)
                .map_err(|_| ArchiveError::CorruptArchive)?
                .to_owned(),
            NameProvenance::Utf8Flag,
        ));
    }
    let mut offset = 0;
    while offset + 4 <= extra.len() {
        let tag = u16::from_le_bytes([extra[offset], extra[offset + 1]]);
        let size = usize::from(u16::from_le_bytes([extra[offset + 2], extra[offset + 3]]));
        offset += 4;
        let Some(value) = extra.get(offset..offset + size) else {
            return Err(ArchiveError::CorruptArchive);
        };
        if tag == 0x7075 && value.len() >= 5 && value[0] == 1 {
            let checksum = u32::from_le_bytes(
                value[1..5]
                    .try_into()
                    .map_err(|_| ArchiveError::CorruptArchive)?,
            );
            if checksum == crc32(raw)
                && let Ok(name) = std::str::from_utf8(&value[5..])
            {
                return Ok((name.to_owned(), NameProvenance::UnicodeExtra));
            }
        }
        offset += size;
    }
    let decoder = match selected {
        NameEncoding::Auto | NameEncoding::Cp437 => None,
        NameEncoding::Utf8 => Some(encoding_rs::UTF_8),
        NameEncoding::Gbk => Some(encoding_rs::GBK),
        NameEncoding::Big5 => Some(encoding_rs::BIG5),
        NameEncoding::ShiftJis => Some(encoding_rs::SHIFT_JIS),
        NameEncoding::Korean => Some(encoding_rs::EUC_KR),
        NameEncoding::Windows1250 => Some(encoding_rs::WINDOWS_1250),
        NameEncoding::Windows1251 => Some(encoding_rs::WINDOWS_1251),
        NameEncoding::Windows1252 => Some(encoding_rs::WINDOWS_1252),
    };
    let name = if let Some(decoder) = decoder {
        decoder
            .decode_without_bom_handling_and_without_replacement(raw)
            .ok_or(ArchiveError::CorruptArchive)?
            .into_owned()
    } else {
        // Unicode CP437 mapping; ASCII control bytes remain controls for path policy to reject.
        const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ";
        let high: Vec<char> = HIGH.chars().collect();
        raw.iter()
            .map(|&byte| {
                if byte < 128 {
                    char::from(byte)
                } else {
                    high[usize::from(byte - 128)]
                }
            })
            .collect()
    };
    let provenance = if selected == NameEncoding::Auto {
        NameProvenance::UncertainCp437
    } else {
        NameProvenance::Explicit(selected)
    };
    Ok((name, provenance))
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}
