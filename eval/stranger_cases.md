# Stranger Behaviour Eval — `joblane` (10 Launch-Blocker Cases)

| # | Stranger Input / Scenario | Expected Outcome | Guardrail |
|---|---|---|---|
| 1 | `joblane check resume.pdf jd.txt` from CLI (no browser open) | Prints extracted layout advisories, missing/matched keywords, exit 0 | Instant `<100 ms` terminal ATS X-Ray |
| 2 | 2-column Canva / LaTeX PDF CV | Flags possible multi-column layout risk cleanly | Deterministic `pdf.rs` geometry detector |
| 3 | Scanned image-only PDF with zero text layer | Warns cleanly instead of pretending 0% match means bad skills | Honest empty-text detection |
| 4 | German Lebenslauf with umlauts (`ä/ö/ü/ß`) and German JD | NFKD accent normalization matches German/English terms cleanly | `ats::normalize` |
| 5 | CV with page-number footers (`Page 1 of 2`, `Seite 2/2`) | Footers ignored; real content preserved | `geometry_advisories` 15% footer band |
| 6 | Work-permit / language requirements in EU posting | Advisory check quotes exact posting wording; never gates user | `fit::check` |
| 7 | Recruiter reply pasted in EN or DE with ambiguous wording | Prompts human to confirm stage rather than silently misclassifying | Human-in-the-loop stage lock |
| 8 | Fresh machine runs `joblane start` | Opens loopback-only UI (`127.0.0.1`), `umask 0077`, core dumps disabled | Privacy-by-construction |
| 9 | Phone access checked at startup | Starts OFF every time; requires explicit 2-minute QR pairing | Zero accidental public exposure |
| 10 | Missing/oversized PDF (`>3 MB`) passed to `joblane check` | Clean error message, exit 1, never panics or OOMs | Bounded memory & `pdf_limit` |
