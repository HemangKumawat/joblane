use crate::browser_install::Result;
use base64::Engine;
use pdf_extract::{MediaBox, OutputDev, OutputError, Transform};
use serde_json::{Value, json};
#[derive(Default)]
struct Layout {
    pages: Vec<Value>,
    lines: Vec<String>,
    line: String,
    line_y: Vec<f64>,
    page_y: f64,
    height: f64,
    bottom: f64,
    x: f64,
    y: f64,
    direction: (f64, f64),
    columns: bool,
    total: usize,
}
impl Layout {
    fn flush(&mut self) {
        if !self.line.trim().is_empty() {
            self.lines.push(std::mem::take(&mut self.line));
            self.line_y.push(self.page_y);
        }
    }
}
impl OutputDev for Layout {
    fn begin_page(
        &mut self,
        _: u32,
        media_box: &MediaBox,
        _: Option<(f64, f64, f64, f64)>,
    ) -> std::result::Result<(), OutputError> {
        self.columns = false;
        self.height = media_box.ury - media_box.lly;
        self.bottom = media_box.lly;
        self.y = f64::NAN;
        self.total = 0;
        Ok(())
    }
    fn end_page(&mut self) -> std::result::Result<(), OutputError> {
        self.flush();
        self.pages.push(json!({
            "lines":std::mem::take(&mut self.lines),"columns":self.columns,
            "height":self.height,"line_y":std::mem::take(&mut self.line_y)
        }));
        Ok(())
    }
    fn output_character(
        &mut self,
        t: &Transform,
        width: f64,
        _: f64,
        size: f64,
        c: &str,
    ) -> std::result::Result<(), OutputError> {
        // Per page and in characters, as the PDF.js bound was: non-Latin CVs are not penalised.
        self.total += c.chars().count();
        if self.total > 80_000 {
            return Err(std::io::Error::other("Too much PDF text").into());
        }
        let scale = t.m11.hypot(t.m12);
        if !scale.is_finite() || scale < f64::EPSILON {
            return Ok(());
        }
        let direction = (t.m11 / scale, t.m12 / scale);
        let x = t.m31 * direction.0 + t.m32 * direction.1;
        let y = -t.m31 * direction.1 + t.m32 * direction.0;
        let font = scale * size.abs();
        if !c.trim().is_empty() {
            if (self.y - y).abs() > 3.0
                || (self.direction.0 - direction.0).abs() + (self.direction.1 - direction.1).abs()
                    > 0.01
            {
                self.flush();
            } else if !self.line.is_empty() && (x - self.x > 120.0 || x - self.x < -font * 2.0) {
                self.columns = true;
                self.flush();
            }
            if !self.line.is_empty()
                && x - self.x > font * 0.15
                && !self.line.ends_with(char::is_whitespace)
            {
                self.line.push(' ');
            }
            // Geometry stays in page space even for rotated writing directions.
            let page_y = t.m32 - self.bottom;
            self.page_y = if self.line.is_empty() {
                page_y
            } else {
                self.page_y.min(page_y)
            };
            self.line.push_str(c);
            self.y = y;
            self.direction = direction;
            self.x = x + width * font;
        } else if !self.line.is_empty() && !self.line.ends_with(' ') {
            self.line.push(' ');
        }
        Ok(())
    }
    fn begin_word(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }
    fn end_word(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }
    fn end_line(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }
}
pub async fn inspect(config: Value) -> Result<Value> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(config["cv_base64"].as_str().ok_or("Missing PDF")?)?;
    if bytes.len() > 2_000_000 || !bytes.starts_with(b"%PDF-") {
        return Err("Invalid PDF".into());
    }
    let mut doc = match lopdf::Document::load_mem(&bytes) {
        Ok(doc) => doc,
        Err(error) => {
            // Some writers insert leading comments without updating xref offsets. Retry only
            // by removing those nonsemantic comments; the library still validates every object.
            let header = bytes
                .iter()
                .position(|b| *b == b'\n')
                .ok_or("Missing PDF header line")?
                + 1;
            let mut start = header;
            while bytes.get(start) == Some(&b'%') {
                let Some(end) = bytes[start..].iter().position(|b| *b == b'\n') else {
                    break;
                };
                start += end + 1;
            }
            if start == header {
                return Err(error.into());
            }
            lopdf::Document::load_mem(&[&bytes[..header], &bytes[start..]].concat())?
        }
    };
    if doc.is_encrypted() || doc.get_pages().len() > 10 {
        return Err("Encrypted PDF or too many pages".into());
    }
    let mut layout = Layout::default();
    crate::pdf_compat::patch(&mut doc)?;
    pdf_extract::output_doc(&doc, &mut layout)?;
    let mut posting = config["job_text"].as_str().unwrap_or("").to_owned();
    if let Some(url) = config["fetch_url"].as_str() {
        let url = reqwest::Url::parse(url)?;
        if url.host_str() != Some("127.0.0.1")
            || url.scheme() != "http"
            || url.port().unwrap_or(0) < 9999
            || ![
                "/posting/greenhouse",
                "/posting/personio",
                "/posting/ambiguous",
                "/posting/linkedin",
            ]
            .contains(&url.path())
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("Only owned postings".into());
        }
        let mut page = crate::browser_page::Page::open(
            &url.origin().ascii_serialization(),
            vec![url.path().into()],
            "",
        )
        .await?;
        // Finish (and close Chrome) well before the gateway's 22 s kill, which would leak the profile.
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            page.send(
                "Emulation.setScriptExecutionDisabled",
                json!({"value":true}),
            )
            .await?;
            page.navigate(url.as_str()).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
                page.eval("document.querySelector('main').innerText")
                    .await?
                    .as_str()
                    .ok_or("Missing posting")?
                    .to_owned(),
            )
        })
        .await;
        page.close().await?;
        posting = result??;
    }
    if posting.len() > 16000 {
        return Err("Posting too long".into());
    }
    Ok(
        json!({"report":crate::ats::report(&layout.pages,&posting,config["confirmed_facts"].as_str().unwrap_or("")),"posting":posting}),
    )
}
pub async fn inspect_value(config: Value) -> Result<Value> {
    inspect(config).await
}

pub async fn run() -> Result<()> {
    use tokio::io::AsyncReadExt;
    let mut input = String::new();
    tokio::io::stdin()
        .take(3_000_001)
        .read_to_string(&mut input)
        .await?;
    if input.len() > 3_000_000 {
        return Err("Input too large".into());
    }
    let config: Value = serde_json::from_str(&input)?;
    let output = if let Some(s) = config["normalize"].as_str() {
        json!({"normalized":crate::ats::normalize(s)})
    } else if let Some(pages) = config["pages"].as_array() {
        json!({"report":crate::ats::report(pages,config["job_text"].as_str().unwrap_or(""),config["confirmed_facts"].as_str().unwrap_or(""))})
    } else {
        inspect(config).await?
    };
    println!("{output}");
    Ok(())
}
