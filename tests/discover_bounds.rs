// Search results are shown only when Save job accepts them unchanged (see parse()).
// Invented postings only; no network.
use super::*;

fn reply(url: &str, title: &str) -> Vec<u8> {
    let job = json!({"public_slug":"synthetic-1","title":title,"company":"Example Lab","url":url});
    json!({"data":[job],"meta":{"total":1,"limit":25,"offset":0}})
        .to_string()
        .into_bytes()
}

#[test]
fn shown_results_pass_save_job_validation() {
    for (url, title) in [
        ("https://example.invalid/jobs/1", "Research assistant"),
        ("https://example.invalid/jobs/1#apply", "Research assistant"),
        ("", "Research assistant"),
        ("https://example.invalid/jobs/1234567", "研究助理"),
    ] {
        let job = parse(&reply(url, title)).unwrap().data.remove(0);
        let mut saved = SaveJob {
            title: job.title,
            company: job.company,
            location: job.location,
            public_slug: job.public_slug,
            posted_at: job.posted_at,
            url: job.url,
            description: job.description,
            job_key: job.job_key,
        };
        assert!(saved.validate().is_ok(), "{url} {title}");
    }
}

#[test]
fn unsaveable_links_and_keys_fail_closed_like_unsafe_links() {
    let long_link = format!("https://example.invalid/{}", "a".repeat(2100));
    // A non-Latin title borrows the link's digit run; 1990 digits exceed the 512-byte key bound.
    let long_digits = format!("https://example.invalid/{}", "1".repeat(1990));
    for (url, title) in [
        (long_link.as_str(), "Research assistant"),
        (long_digits.as_str(), "研究助理"),
        ("javascript:alert(1)", "Research assistant"),
    ] {
        assert_eq!(
            parse(&reply(url, title)).err(),
            Some((StatusCode::BAD_GATEWAY, MALFORMED)),
            "{url:.40}"
        );
    }
}
