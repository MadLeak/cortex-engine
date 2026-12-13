//! Deterministic per-community colors: FNV-1a over the id and salt picks a
//! hue, OKLCH with a fixed chroma and a theme-dependent lightness fixes the
//! rest, and the result is converted to an sRGB `#rrggbb` hex string.

use std::f64::consts::PI;

/// Returns a lowercase `#rrggbb` color derived from `id` and `salt`. The hue
/// comes from a 32-bit FNV-1a hash of `"{id}:{salt}"`; chroma is fixed at
/// 0.065 and `light` selects the OKLCH lightness (0.46 light theme, 0.74
/// dark theme).
pub fn community_color(id: &str, salt: u64, light: bool) -> String {
    // 32-bit FNV-1a over the bytes of "{id}:{salt}".
    let mut h: u32 = 2166136261;
    for b in format!("{id}:{salt}").as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    // Hue in degrees, fixed chroma, theme-dependent lightness.
    let hue = (h % 280) as f64 + 15.0;
    let c = 0.065_f64;
    let l = if light { 0.46 } else { 0.74 };
    // OKLCH -> OKLab.
    let rad = hue * PI / 180.0;
    let (a, b) = (c * rad.cos(), c * rad.sin());
    // OKLab -> LMS cone responses, cubed.
    let lm = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let mm = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let sm = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    // LMS -> linear sRGB.
    let r = 4.0767416621 * lm - 3.3077115913 * mm + 0.2309699292 * sm;
    let g = -1.2684380046 * lm + 2.6097574011 * mm - 0.3413193965 * sm;
    let bl = -0.0041960863 * lm - 0.7034186147 * mm + 1.7076147010 * sm;
    // Gamma-encode sRGB, clamp to [0, 1], round to a byte.
    let gam = |x: f64| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    };
    let byte = |x: f64| (gam(x) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(bl))
}

#[cfg(test)]
mod tests {
    use super::community_color;
    use std::collections::HashSet;

    #[test]
    fn same_id_and_salt_give_same_color() {
        assert_eq!(
            community_color("comm-git", 7, false),
            community_color("comm-git", 7, false)
        );
    }

    #[test]
    fn different_salt_changes_color() {
        assert_ne!(
            community_color("comm-git", 7, false),
            community_color("comm-git", 8, false)
        );
    }

    #[test]
    fn many_ids_give_mostly_distinct_colors() {
        let mut seen = HashSet::new();
        for i in 0..100 {
            seen.insert(community_color(&format!("comm-{i}"), 23, false));
        }
        assert!(seen.len() >= 90);
    }

    #[test]
    fn all_colors_are_hash_plus_lowercase_hex() {
        for i in 0..100 {
            let c = community_color(&format!("comm-{i}"), 3, i % 2 == 0);
            assert_eq!(c.len(), 7);
            assert!(c.starts_with('#'));
            assert_eq!(c, c.to_lowercase());
            assert!(c[1..].chars().all(|ch| ch.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn matches_js_reference() {
        // Reference JS (run with node) for id "comm-git", salt 0, dark theme.
        // The JS hash walks UTF-16 code units while Rust walks UTF-8 bytes,
        // so the equality check uses an ASCII-only id.
        assert_eq!(community_color("comm-git", 0, false), "#a7b182");
    }
}
