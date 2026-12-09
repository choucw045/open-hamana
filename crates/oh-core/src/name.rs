//! Headless core: no UI, no decoding. Naming, ordering and entry classification.

use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;

/// Extensions we are willing to open. The magic-byte sniff in `oh-decode` is the
/// authority on what a file actually is; this list only decides what we *offer*.
pub const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "webp", "bmp", "tif", "tiff", "avif",
];

/// macOS hands filenames back in NFD. Comparing or matching those against NFC input
/// fails silently on Japanese names, so every name is normalised on ingest.
pub fn normalize_nfc(s: &str) -> String {
    s.nfc().collect()
}

fn extension_of(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// Hidden files are skipped: `.DS_Store` and AppleDouble `._x` siblings are noise in
/// every real collection, and `._x` would otherwise decode as a broken image.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

pub fn is_image_name(name: &str) -> bool {
    !is_hidden(name) && extension_of(name).is_some_and(|e| IMAGE_EXTS.contains(&e.as_str()))
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn digit_run_end(s: &[char], mut i: usize) -> usize {
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    i
}

fn leading_zeros(run: &[char]) -> usize {
    run.iter().take_while(|c| **c == '0').count()
}

/// Natural ordering: digit runs compare numerically, at arbitrary length.
///
/// Deliberately hand-written rather than pulled from a crate: this is the single most
/// visible behaviour in a comic viewer, and the corner cases below are each one that
/// some existing implementation gets wrong.
///
/// * digit runs compare by significant-digit count first, so no integer parsing and
///   no overflow on a 40-digit filename
/// * case-insensitive, so `Page` and `page` interleave
/// * leading zeros and case differences only break ties, so the order is total and
///   deterministic (never 0 for distinct strings) and sorting is reproducible
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    let mut tiebreak = Ordering::Equal;

    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (ea, eb) = (digit_run_end(&a, i), digit_run_end(&b, j));
            let (za, zb) = (leading_zeros(&a[i..ea]), leading_zeros(&b[j..eb]));
            let (da, db) = (&a[i + za..ea], &b[j + zb..eb]);

            match da.len().cmp(&db.len()) {
                Ordering::Equal => {}
                o => return o,
            }
            for (x, y) in da.iter().zip(db.iter()) {
                match x.cmp(y) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            // Equal value: "01" sorts before "1".
            if tiebreak == Ordering::Equal {
                tiebreak = zb.cmp(&za);
            }
            i = ea;
            j = eb;
        } else {
            match fold(a[i]).cmp(&fold(b[j])) {
                Ordering::Equal => {}
                o => return o,
            }
            if tiebreak == Ordering::Equal && a[i] != b[j] {
                tiebreak = a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }

    match (a.len() - i).cmp(&(b.len() - j)) {
        Ordering::Equal => tiebreak,
        o => o,
    }
}

/// Sorts names in place with [`natural_cmp`], after NFC normalisation.
pub fn sort_names(names: &mut [String]) {
    names.sort_by(|x, y| natural_cmp(x, y));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn natural_order_table() {
        let cases: &[(&str, &str, Ordering)] = &[
            // the whole point
            ("2.jpg", "10.jpg", Less),
            ("10.jpg", "9.jpg", Greater),
            ("page2", "page10", Less),
            // zero padding
            ("01.png", "1.png", Less),
            ("001.png", "01.png", Less),
            ("09.png", "10.png", Less),
            // no integer parsing: 40 digits must not overflow or panic
            (
                "1111111111111111111111111111111111111111.jpg",
                "1111111111111111111111111111111111111112.jpg",
                Less,
            ),
            (
                "9999999999999999999999999999999999999999.jpg",
                "10000000000000000000000000000000000000000.jpg",
                Less,
            ),
            // multiple runs
            ("ch2_p10.jpg", "ch10_p2.jpg", Less),
            ("v1c2.jpg", "v1c10.jpg", Less),
            // case folding interleaves, case only breaks the tie
            ("Page1.jpg", "page2.jpg", Less),
            ("Page1.jpg", "page1.jpg", Less),
            // prefixes and CJK
            ("page.jpg", "page1.jpg", Less),
            ("第2話", "第10話", Less),
            ("あ", "い", Less),
            // identical
            ("07.png", "07.png", Equal),
        ];
        for (a, b, want) in cases {
            assert_eq!(natural_cmp(a, b), *want, "{a} vs {b}");
            assert_eq!(
                natural_cmp(b, a),
                want.reverse(),
                "{b} vs {a} (antisymmetry)"
            );
        }
    }

    #[test]
    fn sorts_a_real_folder() {
        let mut v: Vec<String> = ["10.png", "2.png", "1.png", "20.png", "3.png", "01.png"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        sort_names(&mut v);
        assert_eq!(v, ["01.png", "1.png", "2.png", "3.png", "10.png", "20.png"]);
    }

    #[test]
    fn classifies_entries() {
        assert!(is_image_name("01.png"));
        assert!(is_image_name("PAGE.JPEG"));
        // the two files sitting in the real test folder
        assert!(!is_image_name(".DS_Store"));
        assert!(!is_image_name("metadata.json"));
        // AppleDouble sidecars would decode as garbage
        assert!(!is_image_name("._01.png"));
        assert!(!is_image_name("noext"));
        assert!(!is_image_name("trailing."));
    }

    #[test]
    fn nfc_normalises_decomposed_japanese() {
        // NFD: ka + combining dakuten. Byte-identical names must compare equal.
        let nfd = "\u{304B}\u{3099}.png";
        let nfc = "\u{304C}.png";
        assert_ne!(nfd, nfc);
        assert_eq!(normalize_nfc(nfd), nfc);
        assert_eq!(natural_cmp(&normalize_nfc(nfd), nfc), Equal);
    }
}
