use std::fmt::Write as _;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest as _, Sha256};

pub(crate) const FILE_HASH_BUFFER_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChecksumAlgorithm {
    Md5,
    Sha256,
}

impl ChecksumAlgorithm {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha256 => "SHA-256",
        }
    }

    pub(crate) const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha256 => "sha256",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileHashDigest {
    pub(crate) sha256: String,
    pub(crate) md5: String,
    pub(crate) bytes_read: u64,
}

impl FileHashDigest {
    pub(crate) fn value(&self, algorithm: ChecksumAlgorithm) -> &str {
        match algorithm {
            ChecksumAlgorithm::Md5 => &self.md5,
            ChecksumAlgorithm::Sha256 => &self.sha256,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileHashError {
    Cancelled,
    NotFound,
    PermissionDenied,
    Io(ErrorKind),
}

impl FileHashError {
    pub(crate) const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::Io(_) => "io_error",
        }
    }

    pub(crate) fn user_message(&self) -> String {
        match self {
            Self::Cancelled => "已取消文件哈希计算".to_owned(),
            Self::NotFound => "本地文件不存在或已被移动，无法计算哈希".to_owned(),
            Self::PermissionDenied => "没有权限读取本地文件，无法计算哈希".to_owned(),
            Self::Io(_) => "读取本地文件失败，请确认文件未被独占占用".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExpectedChecksumParse {
    Empty,
    Valid {
        algorithm: ChecksumAlgorithm,
        hex: String,
    },
    Invalid(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChecksumComparison {
    Empty,
    Invalid(&'static str),
    Pending(ChecksumAlgorithm),
    Matched(ChecksumAlgorithm),
    Mismatched(ChecksumAlgorithm),
}

pub(crate) fn parse_expected_checksum(raw: &str) -> ExpectedChecksumParse {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExpectedChecksumParse::Empty;
    }
    let lowered = trimmed.to_ascii_lowercase();
    let (explicit_algorithm, remainder) = if let Some(rest) = lowered
        .strip_prefix("sha256:")
        .or_else(|| lowered.strip_prefix("sha-256:"))
        .or_else(|| lowered.strip_prefix("sha256="))
        .or_else(|| lowered.strip_prefix("sha-256="))
    {
        (Some(ChecksumAlgorithm::Sha256), rest)
    } else if let Some(rest) = lowered
        .strip_prefix("md5:")
        .or_else(|| lowered.strip_prefix("md5="))
    {
        (Some(ChecksumAlgorithm::Md5), rest)
    } else {
        (None, lowered.as_str())
    };

    let mut normalized = String::with_capacity(remainder.len());
    for ch in remainder.chars() {
        if ch.is_ascii_whitespace() || ch == '-' {
            continue;
        }
        if !ch.is_ascii_hexdigit() {
            return ExpectedChecksumParse::Invalid("校验值包含非十六进制字符");
        }
        normalized.push(ch);
    }

    if normalized.is_empty() {
        return ExpectedChecksumParse::Invalid("请输入有效的十六进制校验值");
    }

    match explicit_algorithm {
        Some(ChecksumAlgorithm::Md5) => {
            if normalized.len() == 32 {
                ExpectedChecksumParse::Valid {
                    algorithm: ChecksumAlgorithm::Md5,
                    hex: normalized,
                }
            } else {
                ExpectedChecksumParse::Invalid("MD5 校验值应为 32 位十六进制字符")
            }
        }
        Some(ChecksumAlgorithm::Sha256) => {
            if normalized.len() == 64 {
                ExpectedChecksumParse::Valid {
                    algorithm: ChecksumAlgorithm::Sha256,
                    hex: normalized,
                }
            } else {
                ExpectedChecksumParse::Invalid("SHA-256 校验值应为 64 位十六进制字符")
            }
        }
        None => match normalized.len() {
            32 => ExpectedChecksumParse::Valid {
                algorithm: ChecksumAlgorithm::Md5,
                hex: normalized,
            },
            64 => ExpectedChecksumParse::Valid {
                algorithm: ChecksumAlgorithm::Sha256,
                hex: normalized,
            },
            _ => ExpectedChecksumParse::Invalid("请输入 32 位 MD5 或 64 位 SHA-256"),
        },
    }
}

pub(crate) fn compare_expected_checksum(
    expected_raw: &str,
    computed: Option<&FileHashDigest>,
) -> ChecksumComparison {
    match parse_expected_checksum(expected_raw) {
        ExpectedChecksumParse::Empty => ChecksumComparison::Empty,
        ExpectedChecksumParse::Invalid(reason) => ChecksumComparison::Invalid(reason),
        ExpectedChecksumParse::Valid { algorithm, hex } => match computed {
            None => ChecksumComparison::Pending(algorithm),
            Some(digest) if digest.value(algorithm) == hex => {
                ChecksumComparison::Matched(algorithm)
            }
            Some(_) => ChecksumComparison::Mismatched(algorithm),
        },
    }
}

pub(crate) fn compute_file_hashes(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<FileHashDigest, FileHashError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(FileHashError::Cancelled);
    }
    let mut file = File::open(path).map_err(map_io_error)?;
    let mut sha256 = Sha256::new();
    let mut md5 = Md5Hasher::new();
    let mut buffer = vec![0u8; FILE_HASH_BUFFER_BYTES];
    let mut bytes_read = 0u64;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FileHashError::Cancelled);
        }
        let read = file.read(&mut buffer).map_err(map_io_error)?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        sha256.update(chunk);
        md5.update(chunk);
        bytes_read = bytes_read.saturating_add(read as u64);
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(FileHashError::Cancelled);
    }

    Ok(FileHashDigest {
        sha256: encode_lower_hex(&sha256.finalize()),
        md5: encode_lower_hex(&md5.finalize()),
        bytes_read,
    })
}

fn map_io_error(error: std::io::Error) -> FileHashError {
    match error.kind() {
        ErrorKind::NotFound => FileHashError::NotFound,
        ErrorKind::PermissionDenied => FileHashError::PermissionDenied,
        kind => FileHashError::Io(kind),
    }
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Pure-Rust streaming RFC 1321 MD5 hasher without external dependencies or unsafe code.
#[derive(Clone)]
pub(crate) struct Md5Hasher {
    state: [u32; 4],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bytes: u64,
}

impl Md5Hasher {
    pub(crate) const fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bytes: 0,
        }
    }

    pub(crate) fn update(&mut self, mut input: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(input.len() as u64);

        if self.buffer_len > 0 {
            let needed = 64 - self.buffer_len;
            if input.len() < needed {
                self.buffer[self.buffer_len..self.buffer_len + input.len()].copy_from_slice(input);
                self.buffer_len += input.len();
                return;
            }
            self.buffer[self.buffer_len..64].copy_from_slice(&input[..needed]);
            let block = self.buffer;
            self.compress(&block);
            self.buffer_len = 0;
            input = &input[needed..];
        }

        let mut chunks = input.chunks_exact(64);
        for chunk in &mut chunks {
            let mut block = [0u8; 64];
            block.copy_from_slice(chunk);
            self.compress(&block);
        }

        let remainder = chunks.remainder();
        if !remainder.is_empty() {
            self.buffer[..remainder.len()].copy_from_slice(remainder);
            self.buffer_len = remainder.len();
        }
    }

    pub(crate) fn finalize(mut self) -> [u8; 16] {
        let total_bits = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;

        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..64].fill(0);
            let block = self.buffer;
            self.compress(&block);
            self.buffer.fill(0);
        } else {
            self.buffer[self.buffer_len..56].fill(0);
        }

        self.buffer[56..64].copy_from_slice(&total_bits.to_le_bytes());
        let block = self.buffer;
        self.compress(&block);

        let mut digest = [0u8; 16];
        for (index, word) in self.state.iter().enumerate() {
            digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        digest
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
            5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76a_a478,
            0xe8c7_b756,
            0x2420_70db,
            0xc1bd_ceee,
            0xf57c_0faf,
            0x4787_c62a,
            0xa830_4613,
            0xfd46_9501,
            0x6980_98d8,
            0x8b44_f7af,
            0xffff_5bb1,
            0x895c_d7be,
            0x6b90_1122,
            0xfd98_7193,
            0xa679_438e,
            0x49b4_0821,
            0xf61e_2562,
            0xc040_b340,
            0x265e_5a51,
            0xe9b6_c7aa,
            0xd62f_105d,
            0x0244_1453,
            0xd8a1_e681,
            0xe7d3_fbc8,
            0x21e1_cde6,
            0xc337_07d6,
            0xf4d5_0d87,
            0x455a_14ed,
            0xa9e3_e905,
            0xfcef_a3f8,
            0x676f_02d9,
            0x8d2a_4c8a,
            0xfffa_3942,
            0x8771_f681,
            0x6d9d_6122,
            0xfde5_380c,
            0xa4be_ea44,
            0x4bde_cfa9,
            0xf6bb_4b60,
            0xbebf_bc70,
            0x289b_7ec6,
            0xeaa1_27fa,
            0xd4ef_3085,
            0x0488_1d05,
            0xd9d4_d039,
            0xe6db_99e5,
            0x1fa2_7cf8,
            0xc4ac_5665,
            0xf429_2244,
            0x432a_ff97,
            0xab94_23a7,
            0xfc93_a039,
            0x655b_59c3,
            0x8f0c_cc92,
            0xffef_f47d,
            0x8584_5dd1,
            0x6fa8_7e4f,
            0xfe2c_e6e0,
            0xa301_4314,
            0x4e08_11a1,
            0xf753_7e82,
            0xbd3a_f235,
            0x2ad7_d2bb,
            0xeb86_d391,
        ];

        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            let start = index * 4;
            *word = u32::from_le_bytes([
                block[start],
                block[start + 1],
                block[start + 2],
                block[start + 3],
            ]);
        }

        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(words[g]);
            let next_d = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = next_d;
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn p1_md5_matches_rfc1321_test_vectors() {
        let vectors = [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (input, expected) in vectors {
            let mut hasher = Md5Hasher::new();
            hasher.update(input.as_bytes());
            assert_eq!(encode_lower_hex(&hasher.finalize()), expected);
        }
    }

    #[test]
    fn p1_compute_file_hashes_matches_standard_vectors_for_empty_and_multichunk_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let cancel = AtomicBool::new(false);

        let empty_path = dir.path().join("empty.bin");
        File::create(&empty_path).expect("create empty file");
        let empty = compute_file_hashes(&empty_path, &cancel).expect("hash empty file");
        assert_eq!(
            empty,
            FileHashDigest {
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                    .to_owned(),
                md5: "d41d8cd98f00b204e9800998ecf8427e".to_owned(),
                bytes_read: 0,
            }
        );

        let abc_path = dir.path().join("abc.bin");
        std::fs::write(&abc_path, b"abc").expect("write abc");
        let abc = compute_file_hashes(&abc_path, &cancel).expect("hash abc");
        assert_eq!(
            abc.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(abc.md5, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(abc.bytes_read, 3);

        // Multi-chunk file larger than FILE_HASH_BUFFER_BYTES to verify streaming buffer continuity.
        let large_path = dir.path().join("multi-chunk.bin");
        let mut payload = vec![0u8; FILE_HASH_BUFFER_BYTES * 2 + 137];
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte = ((index * 31 + 7) % 251) as u8;
        }
        {
            let mut file = File::create(&large_path).expect("create multi-chunk");
            file.write_all(&payload).expect("write multi-chunk");
        }
        let computed = compute_file_hashes(&large_path, &cancel).expect("hash multi-chunk");
        assert_eq!(computed.bytes_read, payload.len() as u64);

        let mut expected_sha = Sha256::new();
        expected_sha.update(&payload);
        assert_eq!(computed.sha256, encode_lower_hex(&expected_sha.finalize()));

        // Chunked MD5 fed in irregular slices must match file stream result.
        let mut irregular_md5 = Md5Hasher::new();
        for slice in payload.chunks(1013) {
            irregular_md5.update(slice);
        }
        assert_eq!(computed.md5, encode_lower_hex(&irregular_md5.finalize()));
    }

    #[test]
    fn p1_compute_file_hashes_respects_cancel_and_missing_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let existing = dir.path().join("data.bin");
        std::fs::write(&existing, b"hello world").expect("write sample");

        let cancelled = AtomicBool::new(true);
        assert_eq!(
            compute_file_hashes(&existing, &cancelled),
            Err(FileHashError::Cancelled)
        );

        let not_cancelled = AtomicBool::new(false);
        assert_eq!(
            compute_file_hashes(&dir.path().join("missing.bin"), &not_cancelled),
            Err(FileHashError::NotFound)
        );
    }

    #[test]
    fn p1_expected_checksum_normalization_and_comparison() {
        let digest = FileHashDigest {
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned(),
            md5: "900150983cd24fb0d6963f7d28e17f72".to_owned(),
            bytes_read: 3,
        };

        assert_eq!(
            compare_expected_checksum("   ", Some(&digest)),
            ChecksumComparison::Empty
        );
        assert_eq!(
            compare_expected_checksum(
                "SHA256: BA7816BF-8F01 CFEA 414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
                Some(&digest)
            ),
            ChecksumComparison::Matched(ChecksumAlgorithm::Sha256)
        );
        assert_eq!(
            compare_expected_checksum("md5: 9001-5098 3CD24FB0D6963F7D28E17F72", Some(&digest)),
            ChecksumComparison::Matched(ChecksumAlgorithm::Md5)
        );
        assert_eq!(
            compare_expected_checksum("900150983cd24fb0d6963f7d28e17f72", None),
            ChecksumComparison::Pending(ChecksumAlgorithm::Md5)
        );
        assert_eq!(
            compare_expected_checksum("900150983cd24fb0d6963f7d28e17f73", Some(&digest)),
            ChecksumComparison::Mismatched(ChecksumAlgorithm::Md5)
        );
        assert!(matches!(
            compare_expected_checksum("sha256:900150983cd24fb0d6963f7d28e17f72", Some(&digest)),
            ChecksumComparison::Invalid(_)
        ));
        assert!(matches!(
            compare_expected_checksum("zzzz", Some(&digest)),
            ChecksumComparison::Invalid(_)
        ));
    }
}
