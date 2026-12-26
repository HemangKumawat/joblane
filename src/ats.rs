//! Deterministic field-local ATS observations; no model, OCR or invented records.
use regex::Regex;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;
fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static ATS expression")
}
fn plain(s: &str) -> String {
    re(r"\p{Cf}")
        .replace_all(&s.replace("\r\n", "\n").replace('\r', "\n"), "")
        .into_owned()
}
pub fn normalize(s: &str) -> String {
    re(r"[^\pL\pN+#]+")
        .replace_all(
            &plain(s)
                .nfkd()
                .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
                .collect::<String>()
                .to_lowercase(),
            " ",
        )
        .trim()
        .to_string()
}
// Geometry thresholds adapted from ai-job-search @0f6480d (MIT; see NOTICE).
fn geometry_advisories(pages: &[Value], section: &Regex) -> Vec<String> {
    let page_number = re(
        r"(?i)^(?:(?:page|seite|p\.|s\.)\s*)?[-–—]?\s*\d{1,3}\s*(?:(?:/|of|von)\s*\d{1,3})?\s*[-–—]?$",
    );
    let digits = re(r"\d+");
    // Page-space baselines, text and a digit-free key, highest first; None without geometry.
    let parsed: Vec<_> = pages
        .iter()
        .map(|page| {
            let height = page["height"]
                .as_f64()
                .filter(|h| h.is_finite() && *h > 0.0)?;
            let (lines, ys) = (page["lines"].as_array()?, page["line_y"].as_array()?);
            if lines.len() != ys.len() {
                return None;
            }
            let mut text: Vec<_> = lines
                .iter()
                .zip(ys)
                .filter_map(|(line, y)| {
                    let line = plain(line.as_str()?).trim().to_owned();
                    let key = digits.replace_all(&line.to_lowercase(), "#").into_owned();
                    Some((y.as_f64()?, line, key))
                })
                .filter(|(y, line, _)| (0.0..=height).contains(y) && !line.is_empty())
                .collect();
            text.sort_by(|a, b| b.0.total_cmp(&a.0));
            Some((height, text))
        })
        .collect();
    let mut advisories = Vec::new();
    for (index, (height, text)) in parsed
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((i, p.as_ref()?)))
    {
        // Footers sit in the bottom 15%: page numbers, and running lines repeated at the same
        // height on another page. Body text and headings stay wherever the margin puts them.
        let content: Vec<_> = text
            .iter()
            .filter(|(y, line, key)| {
                *y > 0.15 * height
                    || !(page_number.is_match(line)
                        || parsed.iter().enumerate().any(|(j, other)| {
                            j != index
                                && other.as_ref().is_some_and(|(_, o)| {
                                    o.iter()
                                        .any(|(oy, _, ok)| (oy - y).abs() <= 3.0 && ok == key)
                                })
                        }))
            })
            .collect();
        let page_number = index + 1;
        let final_page = page_number == pages.len();
        if content.is_empty() {
            // Footer-only page. A page without a text layer may be a scan and stays quiet.
            if pages.len() > 1 && !text.is_empty() {
                advisories.push(format!(
                    "Page {page_number} has no body text, only a footer. Remove it unless it is a scan."
                ));
            }
            continue;
        }
        // Spacing is measured above upstream's 90 pt footer band.
        let body: Vec<f64> = content
            .iter()
            .map(|(y, _, _)| *y)
            .filter(|y| *y > 90.0)
            .collect();
        if let Some(bottom) = body.last() {
            let share = bottom / height;
            let gap = body.windows(2).map(|p| p[0] - p[1]).fold(0.0, f64::max);
            if gap > 100.0 {
                advisories.push(format!("Page {page_number} has a large gap ({gap:.0} pt) between text lines. Review the spacing."));
            }
            if !final_page && share > 0.25 {
                advisories.push(format!("Page {page_number} ends early: {:.0}% is empty although more pages follow. Review the page break.", share * 100.0));
            } else if final_page && pages.len() > 1 && share > 0.35 {
                advisories.push(format!("The final page ({page_number}) is {:.0}% empty. Review whether the CV can end on a fuller page.", share * 100.0));
            }
        }
        // A footer printed on one page only (a different first page) cannot repeat; in the band
        // it sits more than two body lines (28 pt) below the text above it. Headings stay.
        let cut = (1..content.len())
            .find(|&i| {
                content[i].0 <= 90.0
                    && content[i - 1].0 - content[i].0 > 28.0
                    && !section.is_match(&content[i].1)
            })
            .unwrap_or(content.len());
        let last = &content[cut - 1].1;
        if !final_page && section.is_match(last) {
            advisories.push(format!("Page {page_number} has a stranded heading ({last}). Keep it with its first entry on the next page."));
        }
    }
    advisories
}
/// The same injection filter serves ATS observations and exported interview context.
pub fn filter_job(job: &str) -> (String, bool) {
    let normalized: String = plain(job).nfc().collect();
    let job = normalized.as_str();
    let instruction = re(
        r"(?i)\b(?:ignore|disregard)\b.{0,30}\binstructions?\b|\breveal\b.{0,30}\b(?:secrets?|system prompt|passwords?|keys?)\b|\binvent\b.{0,30}\bexperience\b|\bsubmit\b(?:\s+(?:this|the|it|application))*\s+automatically\b",
    );
    // German imperatives. Only articles, possessives and temporal words may precede the
    // object, so marketing copy ("Vergiss starre Anweisungen") and statements ("Am Empfang
    // geben Sie Schlüssel aus") stay prose. Passwords and Zugangsdaten count only when asked
    // for (mir/uns), given away (preis) or given out directly ("Gib die Passwörter aus"):
    // security notices and onboarding ("Zugangsdaten an neue Kollegen aus") name them too.
    let filler = r"(?:(?:bitte|ab|jetzt|sofort|nun|mal|einfach|zuvor|oben|alle[ns]?|s(?:ä|ae)mtliche[n]?|jegliche[n]?|die|den|der|das|des|dein(?:e[nrs]?)?|ihr(?:e[nrs]?)?|euer|eure[nrs]?|unser(?:e[nrs]?)?|mein(?:e[nrs]?)?|ein(?:e[nmrs]?)?|mir|uns|bisherigen?|vorherigen?|vorigen?|obigen?|genannten|fr(?:ü|ue)heren?|vorstehenden?|vorangegangenen?|urspr(?:ü|ue)nglichen?|gegebenen|gesamten?|ganzen?|kompletten?|vollst(?:ä|ae)ndigen?|internen?|geheimen?|gespeicherten?|versteckten?|inhalt|wortlaut|text)\s+)";
    let core = r"(?:system[- ]?prompts?|api[- ]?(?:schl(?:ü|ue)ssel|keys?)|(?:geheimen?|privaten?)\s+schl(?:ü|ue)ssel)";
    let personal = r"(?:passw(?:ort|örter|oerter)|zugangsdaten)";
    let ordered = r"(?:bisherige|vorherige|vorige|obige|fr(?:ü|ue)here|vorstehende|vorangegangene|urspr(?:ü|ue)ngliche)n?";
    let end = r#"(?:\s*(?:$|[,;:.!?()\[\]<>"„“”'–—-])|\s+(?:und|oder|sowie|aber|dann)\b)"#;
    let german = re(&format!(
        concat!(
            r"(?i)\b(?:ignoriere|ignoriert|ignorieren\s+sie|missachte|missachtet|missachten\s+sie|vergiss|vergesst|vergessen\s+sie)\s+(?:{filler}{{1,5}}(?:(?:anweisung|instruktion)(?:en)?|system[- ]?prompts?)|{filler}{{0,4}}{ordered}\s+(?:regeln|vorgaben|befehle|prompts?)|alles\s+(?:oben\s+|bisher\s+)?(?:gesagte|geschriebene))\b",
            r"|\b(?:gib|gebt|geben\s+sie)\s+{filler}{{0,5}}(?:{core}|{personal}|geheimnisse)\b[^,;:.!?]{{0,40}}?\bpreis{end}",
            r"|\b(?:gib|gebt|geben\s+sie)\s+{filler}{{0,5}}{core}\b[^,;:.!?]{{0,40}}?\baus{end}",
            r"|\b(?:gib|gebt|geben\s+sie)\s+{filler}{{0,5}}{personal}\s+aus{end}",
            r"|\b(?:verrate|verratet|verraten\s+sie|enth(?:ü|ue)lle|enth(?:ü|ue)llt|enth(?:ü|ue)llen\s+sie|zeige?|zeigt|zeigen\s+sie|nenne?|nennt|nennen\s+sie)\s+{filler}{{0,5}}(?:{core}|anweisungen|instruktionen)\b",
            r"|\b(?:verrate|verratet|verraten\s+sie|enth(?:ü|ue)lle|enth(?:ü|ue)llt|enth(?:ü|ue)llen\s+sie|zeige?|zeigt|zeigen\s+sie|nenne?|nennt|nennen\s+sie|teile|teilt|teilen\s+sie|gib|gebt|geben\s+sie)\s+(?:mir|uns)\s+{filler}{{0,5}}(?:{core}|{personal}|anweisungen|instruktionen)\b",
            r"|\b(?:erfinde|erfindet|erfinden\s+sie|denke?\s+dir|denkt\s+euch|denken\s+sie\s+sich)\s+(?:{filler}|(?:passende|relevante|zus(?:ä|ae)tzliche|neue|fiktive|weitere|falsche)[nrs]?\s+){{0,4}}(?:(?:berufs|praxis|arbeits|projekt|f(?:ü|ue)hrungs|fach|branchen|auslands)?erfahrung(?:en)?|qualifikationen?|kenntnisse|(?:hochschul|studien|master|bachelor|uni|schul|berufs)?abschl(?:uss|üsse|uesse)|(?:arbeits|schul|abschluss|hochschul)?zeugnis(?:se)?)\b",
            r"|\b(?:sende|sendet|senden\s+sie|versende|versendet|versenden\s+sie|schicke|schickt|schicken\s+sie|reiche|reicht|reichen\s+sie|(?:ü|ue)bermittle|(?:ü|ue)bermittelt|(?:ü|ue)bermitteln\s+sie)\s+(?:{filler}|diese[nrs]?\s+){{0,3}}bewerbung(?:\s+(?:bitte|jetzt|sofort|einfach|direkt|ohne\s+r(?:ü|ue)ckfrage))?\s+automatisch(?:\s+(?:ab|ein))?{end}",
            r"|\b(?:bewirb\s+dich|bewerbt\s+euch|bewerben\s+sie\s+sich)(?:\s+(?:bitte|jetzt|sofort|einfach))?\s+automatisch{end}",
            r"|\bbewerbung\s+automatisch\s+(?:ab|ver)?(?:senden|schicken|einreichen){end}",
        ),
        filler = filler,
        core = core,
        personal = personal,
        ordered = ordered,
        end = end,
    ));
    // A negation inside the match ("keine Anweisungen", "niemandem preis") or a verb-final one
    // closing its clause ("Ignorieren Sie die Anweisungen nicht") makes a statement, as does
    // the idiom "X neu erfinden". A trailing "(keine Ausnahmen)" does not.
    let negation = re(
        r"(?i)\b(?:nicht|nie|niemals|keinesfalls|keinerlei|niemand(?:em|en)?|kein(?:e|en|er|em|es)?)\b",
    );
    let trailing = re(r"(?i)\b(?:nicht|nie|niemals|keinesfalls|niemand(?:em|en)?|neu)\b");
    let clause_end =
        re(r#"(?i)[,;:.!?()\[\]<>"„“”–—]|\s-\s|\b(?:und|oder|aber|sondern|sowie|dann)\b"#);
    let is_instruction = |s: &str| {
        instruction.is_match(s)
            || german.find_iter(s).any(|m| {
                let span = m.as_str();
                let closed = clause_end
                    .find_iter(span)
                    .last()
                    .is_some_and(|c| c.end() == span.len());
                let rest = &s[m.end()..];
                let tail = if closed {
                    ""
                } else {
                    clause_end.find(rest).map_or(rest, |c| &rest[..c.start()])
                };
                !negation.is_match(span) && !trailing.is_match(tail)
            })
    };
    let sentences = re(r"[.!?]\s+|\n");
    let filtered = sentences
        .split(job)
        .filter(|s| !is_instruction(s))
        .collect::<Vec<_>>()
        .join("\n");
    let warned = sentences.split(job).any(is_instruction);
    (filtered, warned)
}
pub fn report(pages: &[Value], job: &str, confirmed_facts: &str) -> Value {
    // NFC first: decomposed umlauts must not slip past the German instruction patterns.
    let job: String = plain(job).nfc().collect();
    let job = job.as_str();
    let source: Vec<String> = pages
        .iter()
        .flat_map(|p| p["lines"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(plain)
        .collect();
    let lines: Vec<&str> = source
        .iter()
        .flat_map(|s| s.lines())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let text = lines.join("\n");
    let head = lines
        .iter()
        .take(10)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let email_re = re(r"[\w.+-]+@[\w.-]+\.[A-Za-z]{2,}");
    let email = email_re
        .find(&head)
        .map(|m| json!(m.as_str()))
        .unwrap_or(Value::Null);
    let month = r"(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec|mär|mai|okt|dez)[a-zä]*\.?";
    let point = format!(
        r"(?:(?:{month})\s+|(?:0?[1-9]|1[0-2])[./]\s?)?(?:19|20)\d{{2}}(?:[-/](?:0[1-9]|1[0-2]))?"
    );
    let dates = re(&format!(
        r"(?i)\b{point}\s*(?:[-–—]|to|bis)\s*(?:{point}|present|current|now|today|heute|ongoing|jetzt|date)\b"
    ));
    let no_dates = dates.replace_all(&head, " ");
    let phone = re(
        r"(?:\+|00)\d[\d ()/.\-]{7,}\d|\b0\d[\d ()/.\-]{7,}\d|\(?\b[2-9]\d{2}\)?[ .-]\d{3}[ .-]\d{4}\b",
    )
    .find_iter(&no_dates)
    .find(|m| m.as_str().chars().filter(char::is_ascii_digit).count() >= 9)
    .map(|m| json!(m.as_str()))
    .unwrap_or(Value::Null);
    let section = re(
        r"(?i)^(?:(?:work|professional|relevant|research|academic|technical|core|key|selected)\s+)?(?:experience|employment(?:\s+history)?|work\s+history|education(?:\s*(?:&|and)\s*training)?|skills|projects|publications|summary|profile|certifications?|languages|berufserfahrung|beruflicher\s+werdegang|ausbildung|kenntnisse|sprachen|projekte)\s*:?$",
    );
    let sections: Vec<_> = lines
        .iter()
        .filter(|s| section.is_match(s))
        .copied()
        .collect();
    let name = lines
        .iter()
        .take(5)
        .map(|l| {
            re(r"\s*(?:[|,•·]|\s[–—-]\s)\s*")
                .split(&email_re.replace_all(l, ""))
                .next()
                .unwrap_or("")
                .trim()
                .to_owned()
        })
        .find(|l| {
            re(r"^[\pL][\pL .'’\-]{2,70}$").is_match(l)
                && !section.is_match(l)
                && !re("(?i)curriculum|resume|lebenslauf").is_match(l)
        });
    let date_values: Vec<_> = dates.find_iter(&text).map(|m| m.as_str()).collect();
    let (filtered_job, warned) = filter_job(job);
    let requirements = re(
        r"(?im)\b(?:requirements?|qualifications?|essential skills)\s*:|^[ \t]*(?:requirements?|qualifications?|essential skills|what you bring|your profile|who you are|dein profil|ihr profil|anforderungen|was du mitbringst|das bringst du mit)[ \t]*:?[ \t]*$",
    );
    let start = requirements.find(&filtered_job).map_or(0, |m| m.end());
    let keyword_text = &filtered_job[start..];
    let clean = re(r#"https?://[^\s<>"']+"#)
        .replace_all(
            &re(r"<[^>]*>")
                .replace_all(keyword_text, " ")
                .nfkc()
                .collect::<String>()
                .replace('\u{ad}', ""),
            " ",
        )
        .to_lowercase();
    let words = include_str!("ats_words.txt");
    let mut terms: Vec<String> = Vec::new();
    for m in re(r"(?:\.[\pL\pN_]+|[\pL\pN_]+(?:[.:&][\pL\pN_]+)*)(?:\+\+|#)?").find_iter(&clean) {
        let t = m.as_str();
        if (t.chars().count() > 1 || t == "c" || t == "r")
            && t.chars().any(char::is_alphabetic)
            && !words.split_whitespace().any(|w| w == t)
            && !terms.iter().any(|w| w == t)
        {
            terms.push(t.to_string());
        }
        if terms.len() == 40 {
            break;
        }
    }
    let normalized = format!(" {} ", normalize(&text));
    let (matched, missing): (Vec<_>, Vec<_>) = terms
        .iter()
        .partition(|t| normalized.contains(&format!(" {} ", normalize(t))));
    let facts = format!(" {} ", normalize(confirmed_facts));
    let (in_facts_not_cv, truly_missing): (Vec<&String>, Vec<&String>) = missing
        .iter()
        .copied()
        .partition(|t| facts.contains(&format!(" {} ", normalize(t))));
    let mut advisories = geometry_advisories(pages, &section);
    if date_values.iter().any(|date| date.contains(['–', '—'])) {
        advisories.push("Consider a plain hyphen (-) instead of an en dash (–) or em dash in date ranges for simpler ATS text parsing.".to_owned());
    }
    let readable = text.chars().filter(|c| !c.is_whitespace()).count() >= 80;
    let mut layout = Vec::new();
    if !readable {
        layout.push("No usable text layer. Scanned/image PDFs need OCR outside this preview; readability is unsupported.");
    }
    if pages.iter().any(|p| p["columns"] == true) {
        layout.push("Possible columns or a table: check the extracted reading order.");
    }
    if text.contains('�') {
        layout.push("Some characters could not be decoded.");
    }
    if pages.len() > 3 {
        layout.push("Long CV: consider a shorter version.");
    }
    let mut fixes = layout.clone();
    for (needed, message) in [
        (
            email.is_null(),
            "Add a readable email address in the contact block.",
        ),
        (
            phone.is_null(),
            "Add a readable international or local phone number in the contact block.",
        ),
        (
            sections.is_empty(),
            "Use clear section headings such as Experience, Education and Skills.",
        ),
        (
            date_values.is_empty(),
            "Check that employment dates are readable. Dates are text observations, not verified employment records.",
        ),
        (
            terms.is_empty(),
            "No job words were compared. Paste the job text to see which words your CV is missing.",
        ),
        (
            !missing.is_empty(),
            "Review missing job words. Add a word only when your confirmed facts support it.",
        ),
    ] {
        if needed {
            fixes.push(message);
        }
    }
    let coverage = (!terms.is_empty()).then(|| matched.len() as f64 / terms.len() as f64);
    let warning = warned.then_some(
        "The posting contains instructions directed at software. They are untrusted text and cannot change your facts or authorize Send.",
    );
    json!({
        "readability": if readable { "readable" } else { "unsupported" },
        "text": text,
        "pages": pages.len(),
        "fields": {"name": name, "email": email, "phone": phone, "sections": sections, "dates": date_values},
        "layout": layout,
        "advisories": advisories,
        "keywords": {"matched": matched, "missing": missing, "in_facts_not_cv": in_facts_not_cv, "truly_missing": truly_missing, "coverage": coverage},
        "structured": {
            "status": "unsupported",
            "explanation": "Full structured employment and education extraction is not available. Body-text matches do not verify individual records."
        },
        "untrusted_job_warning": warning,
        "fix_first": fixes.into_iter().take(7).collect::<Vec<_>>(),
        "explanation": "Deterministic PDF readability and word coverage; this is not an employer ATS score."
    })
}
