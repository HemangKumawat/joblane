use crate::state::App;
use axum::{extract::State, http::HeaderMap, response::Html};
use std::sync::Arc;

/// Maintainer: paste the project's HTTPS support/donation link here, e.g. "https://…".
/// Empty hides the button. Release builds compile it in; the DONATE_URL env var overrides it.
pub const DONATE_URL: &str = "";

pub fn url(value: &str) -> Result<Option<String>, &'static str> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let url = reqwest::Url::parse(value).map_err(|_| "DONATE_URL must be an https URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || value.chars().any(char::is_control)
    {
        return Err("DONATE_URL must be an https URL without credentials");
    }
    Ok(Some(url.to_string()))
}
fn render(url: Option<&str>) -> String {
    let link = url.map(|url| format!(
        "<a class=\"support-link\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">Support this project</a>",
        url.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
    )).unwrap_or_default();
    include_str!("ui/index.html").replace("<!-- SUPPORT_LINK -->", &link)
}
pub async fn page(State(app): State<Arc<App>>, headers: HeaderMap) -> Html<String> {
    let mut page = render(app.donate_url.as_deref());
    if app.local_mode && app.update_source.is_some() && !crate::phones::is_phone(&headers) {
        page = page.replace("id=\"update-settings\" hidden", "id=\"update-settings\"");
    }
    Html(page)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maintainer_support_link_is_valid_when_set() {
        // Fail the check suite, never a user's startup, on a bad compiled-in link.
        url(DONATE_URL).expect("DONATE_URL constant must be empty or an https URL");
    }
    #[test]
    fn support_link_is_optional_https_and_escaped() {
        assert_eq!(url("").unwrap(), None);
        assert!(!render(None).contains("Support this project"));
        let target = url("https://example.org/support?a=1&b=2").unwrap().unwrap();
        let page = render(Some(&target));
        assert!(page.contains("https://example.org/support?a=1&amp;b=2"));
        assert!(page.contains("target=\"_blank\" rel=\"noopener noreferrer\""));
        for invalid in [
            "http://example.org",
            "javascript:alert(1)",
            "//example.org",
            "https://user:pass@example.org",
            "https://example.org\n",
        ] {
            assert!(url(invalid).is_err(), "{invalid}");
        }
    }
}
