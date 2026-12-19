//! The per-vault bearer token: `_brain/state/mcp.token`, made on first use and kept out of git.
//! Port of `token_path`, `ensure_token` and `token_ok` of scripts/cortex_mcp.py.
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq;

/// The line the vault's `.gitignore` gets.
pub const TOKEN_IGNORE: &str = "_brain/state/mcp.token";

pub fn token_path(vault: &Path) -> PathBuf {
    vault.join("_brain").join("state").join("mcp.token")
}

/// `secrets.token_urlsafe(32)`: 32 random bytes, base64url without padding.
fn new_token() -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the operating system has a random source");
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        let symbols = chunk.len() + 1;
        for i in 0..symbols {
            out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
        }
    }
    out
}

/// The vault's MCP token, made on first use, and kept out of git: the vault's `.gitignore` gets its line.
pub fn ensure_token(vault: &Path) -> String {
    let p = token_path(vault);
    let mut tok = std::fs::read_to_string(&p)
        .map(|t| t.trim().to_string())
        .unwrap_or_default();
    if tok.is_empty() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        tok = new_token();
        let _ = std::fs::write(&p, format!("{tok}\n"));
    }
    keep_ignored(
        vault,
        "the MCP token: the agent's key to this cortex, never committed",
        TOKEN_IGNORE,
    );
    tok
}

/// Adds `line`, under a comment saying `why`, to the vault's `.gitignore` when it lacks it.
pub fn keep_ignored(vault: &Path, why: &str, line: &str) {
    let gi = vault.join(".gitignore");
    let text = std::fs::read_to_string(&gi).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    if lines.iter().any(|l| l.trim() == line) {
        return;
    }
    let lead = if lines.last().is_some_and(|l| !l.trim().is_empty()) {
        "\n"
    } else {
        ""
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&gi)
    {
        let _ = std::io::Write::write_all(&mut f, format!("{lead}# {why}\n{line}\n").as_bytes());
    }
}

/// A new MCP token for the vault: the old one stops working at once (`token_ok` rereads the file).
pub fn rotate_token(vault: &Path) -> String {
    let p = token_path(vault);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tok = new_token();
    let _ = std::fs::write(&p, format!("{tok}\n"));
    tok
}

/// `Authorization: Bearer <the vault's token>`, compared in constant time. The file is read on every call, so a
/// new token written to it takes over at once and the old one stops working; a missing file lets nobody in.
pub fn token_ok(vault: &Path, header: Option<&str>) -> bool {
    let got = header.unwrap_or("").trim();
    if got.len() < 7 || !got.is_char_boundary(7) || !got[..7].eq_ignore_ascii_case("bearer ") {
        return false;
    }
    let Ok(want) = std::fs::read_to_string(token_path(vault)) else {
        return false;
    };
    let want = want.trim();
    !want.is_empty() && bool::from(got[7..].trim().as_bytes().ct_eq(want.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("cortex-mcp-token-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_token_is_43_urlsafe_characters() {
        let t = new_token();
        assert_eq!(t.len(), 43);
        assert!(t
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(t, new_token());
    }

    #[test]
    fn the_token_lives_in_the_vault_and_stays_out_of_git() {
        let v = tmp("make");
        let tok = ensure_token(&v);
        assert_eq!(std::fs::read_to_string(token_path(&v)).unwrap().trim(), tok);
        assert_eq!(ensure_token(&v), tok, "a second call keeps it");
        let gi = std::fs::read_to_string(v.join(".gitignore")).unwrap();
        assert_eq!(gi.matches(TOKEN_IGNORE).count(), 1);
        assert!(token_ok(&v, Some(&format!("Bearer {tok}"))));
        assert!(token_ok(&v, Some(&format!("  bearer   {tok}  "))));
    }

    #[test]
    fn no_token_or_a_wrong_one_is_refused() {
        let v = tmp("wrong");
        assert!(
            !token_ok(&v, Some("Bearer anything")),
            "a missing file lets nobody in"
        );
        let tok = ensure_token(&v);
        for h in [
            None,
            Some(""),
            Some("Bearer nope"),
            Some("Basic x"),
            Some(&*tok),
        ] {
            assert!(!token_ok(&v, h), "{h:?}");
        }
        std::fs::write(token_path(&v), "rotated\n").unwrap();
        assert!(
            !token_ok(&v, Some(&format!("Bearer {tok}"))),
            "a new token replaces the old one"
        );
        assert!(token_ok(&v, Some("Bearer rotated")));
    }
}
