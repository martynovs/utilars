//! Deterministic, format-valid on-chain address and transaction-hash generation.

use sha2::{Digest as _, Sha256};

const BECH32_ALPHABET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BASE58_ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Generate a deterministic, format-valid address for `family` (e.g. `EVM`, `BITCOIN`, `SOLANA`, `TRON`).
pub fn generate_address(family: &str, testnet: bool, seed: &str) -> String {
    let digest = Sha256::digest(format!("utila-mock-addr:{family}:{seed}").as_bytes());
    match family.to_ascii_uppercase().as_str() {
        "BITCOIN" | "BTC" => {
            let prefix = if testnet { "tb1q" } else { "bc1q" };
            let body = encode_alphabet(&digest, BECH32_ALPHABET, 38);
            format!("{prefix}{body}")
        }
        "SOLANA" | "SOL" => encode_alphabet(&digest, BASE58_ALPHABET, 44),
        "TRON" | "TVM" => {
            let body = encode_alphabet(&digest, BASE58_ALPHABET, 33);
            format!("T{body}")
        }
        _ => format!("0x{}", hex_bytes(&digest, 20)),
    }
}

/// Generate a deterministic 32-byte `0x`-prefixed transaction hash.
pub fn generate_tx_hash(seed: &str) -> String {
    let digest = Sha256::digest(format!("utila-mock-tx:{seed}").as_bytes());
    format!("0x{}", hex_bytes(&digest, 32))
}

const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";

fn hex_bytes(bytes: &[u8], count: usize) -> String {
    let mut out = String::with_capacity(count * 2);
    for &b in bytes.iter().take(count) {
        let hi = HEX_CHARS.get(usize::from(b >> 4)).copied().unwrap_or(b'0');
        let lo = HEX_CHARS
            .get(usize::from(b & 0x0f))
            .copied()
            .unwrap_or(b'0');
        out.push(char::from(hi));
        out.push(char::from(lo));
    }
    out
}

fn encode_alphabet(seed: &[u8], alphabet: &[u8], len: usize) -> String {
    let mut out = String::with_capacity(len);
    let mut state = seed.to_vec();
    while out.len() < len {
        for &byte in &state {
            if out.len() == len {
                break;
            }
            if let Some(&ch) = alphabet.get(usize::from(byte) % alphabet.len()) {
                out.push(char::from(ch));
            }
        }
        state = Sha256::digest(&state).to_vec();
    }
    out
}
