# MEMO — `joblane`

1. **What it is:** A free, open-source, single-binary local Rust workspace (`joblane`, MIT, optional in-app Donate button) that X-rays what an ATS actually reads from your PDF CV, compares it to a job description, tracks your applications locally, and embeds a terminal for your own Claude Code / Codex / Gemini CLI.
2. **Who it is for (1 named human):** A technical or international job seeker in Germany/EU applying across Workday, Personio, and Greenhouse who wants honest ATS diagnostics and grounded AI tailoring without handing their CV to a SaaS tracker.
3. **What it is NOT:**
   - NOT a hosted cloud SaaS or paywalled resume builder (100% local SQLite, free OSS + donate).
   - NOT a LinkedIn auto-apply spammer or stealth bot (**LinkedIn is always manual**; no CAPTCHA bypasses).
   - NOT an AI resume fabricator — missing keywords prompt you to verify real facts, never invent experience.
4. **How AI stays useful here:** Deterministic Rust PDF layout & keyword extraction (`pdf.rs` + `ats.rs`) feeds exact structured gap observations into the user's own local Claude Code / Codex / Gemini terminal so tailored answers stay 100% grounded in verified facts.
5. **Done for v0.1 / Smallest proof:** `joblane check cv.pdf jd.txt` prints a crisp CLI ATS X-Ray in `<100 ms`; `curl | sh && joblane start` boots with zero Docker/Node/login; `OWNER/REPO` placeholders replaced with `HemangKumawat/joblane`; 10-CV ATS eval documented.
