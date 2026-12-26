// Adapted from tools/job_key.py and tests/test_job_key.py:
// https://github.com/MadsLorentzen/ai-job-search @0f6480d
// MIT, Copyright (c) 2026 Mads Lorentzen. Full notice retained in docs/licenses/.
use regex::Regex;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

const COMPANY_MAX: usize = 40;
const TITLE_MAX: usize = 60;
const HASH_LEN: usize = 6;
static NON_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
static LOST_LETTERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}--\p{Script=Latin}]").unwrap());
// ASCII digits only: upstream's Unicode \d keeps "１２３４５６" and emits a non-canonical key.
static JOB_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]{6,}").unwrap());
static CANONICAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[a-z0-9][a-z0-9-]*_[a-z0-9][a-z0-9-]*\z").unwrap());

/// Lowercase ASCII slug; non-Latin scripts can legitimately reduce to empty.
pub fn slugify(text: &str) -> String {
    let ascii: String = text.nfkd().filter(char::is_ascii).collect();
    NON_SLUG
        .replace_all(&ascii.to_ascii_lowercase(), "-")
        .trim_matches('-')
        .to_owned()
}

fn lost_letters(text: &str) -> bool {
    // Latin letters without decompositions (ø, æ, ß, ł) keep their historic keys.
    // Script=Latin, not upstream's "LATIN" name prefix: differs only for Ⅎ ⅎ Ↄ ᴯ ᴻ ᵎ 𐞀
    // (lossy upstream) and Tangut, which Python's unicodedata leaves unnamed.
    LOST_LETTERS.is_match(&text.nfkd().collect::<String>())
}

fn hash(text: &str) -> String {
    // SHA-1 is upstream's identity suffix, never a security or integrity check.
    digest(&SHA1_FOR_LEGACY_USE_ONLY, text.as_bytes()).as_ref()[..HASH_LEN / 2]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn cap(slug: String, limit: usize) -> String {
    if slug.len() <= limit {
        return slug;
    }
    // Only slugify's ASCII output reaches this byte boundary.
    format!("{}-{}", slug[..limit].trim_end_matches('-'), hash(&slug))
}

/// Stable company/title identity, with URL-based fallbacks for lossy titles.
pub fn make_key(company: &str, title: &str, url: &str) -> String {
    let mut company_slug = cap(slugify(company), COMPANY_MAX);
    if company_slug.is_empty() || lost_letters(company) {
        // ponytail: stdlib lowercase instead of Python casefold. Casefold folds 273
        // characters further (ß→ss, ς and word-final Σ→σ, µ→μ, ſ→s, ﬁ→fi, Greek
        // symbol variants, Cherokee), so lossy company hashes differ for those names;
        // trim() also keeps \x1c-\x1f that strip() drops. Upgrade only with a key migration.
        let name: String = company.trim().to_lowercase().nfc().collect();
        company_slug = if name.is_empty() {
            "unknown-company".to_owned()
        } else if company_slug.is_empty() {
            format!("company-{}", hash(&name))
        } else {
            format!("{company_slug}-{}", hash(&name))
        };
    }
    let mut title_slug = cap(slugify(title), TITLE_MAX);
    if title_slug.is_empty() || lost_letters(title) {
        if let Some(id) = JOB_ID.find(url) {
            title_slug = if title_slug.is_empty() {
                id.as_str().to_owned()
            } else {
                format!("{title_slug}-{}", id.as_str())
            };
        } else {
            // A URL alone identifies a posting even when it is relisted with a new title.
            let suffix = hash(if url.is_empty() { title } else { url });
            if title_slug.is_empty() {
                let basis = slugify(if title.is_empty() { url } else { title });
                title_slug = if basis.is_empty() {
                    format!("untitled-{suffix}")
                } else {
                    basis
                };
            } else {
                title_slug = format!("{title_slug}-{suffix}");
            }
        }
    }
    format!("{company_slug}_{title_slug}")
}

/// Exactly one underscore separates two nonempty ASCII slugs; no path separators.
pub fn is_canonical(key: &str) -> bool {
    CANONICAL.is_match(key)
}

#[cfg(test)]
#[path = "../tests/job_key.rs"]
mod tests;
