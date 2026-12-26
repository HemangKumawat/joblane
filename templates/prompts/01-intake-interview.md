# Prompt 01 — Candidate Intake & Verified Facts Extraction

Use this prompt (or follow it directly as an AI coding agent) when onboarding a new person onto this repository.

## Rules (Non-Negotiable)
1. Store ALL personal files strictly inside `local/` (which is `.gitignore`d). Never edit `templates/` with real personal data.
2. **Evidence only:** Every skill, role, employer, date, degree, language level, and metric written into `local/facts.json` must come verbatim from the user's CV, portfolio, or explicit answers. Never guess or invent experience.
3. Keep missing items as explicit questions rather than assumptions.

## Step-by-Step Protocol
1. Run `python3 -m pipeline init` to create `local/`.
2. Read the candidate's existing CV (PDF or Markdown) and/or ask them:
   - **Target roles & levels:** Exact titles they want (and titles/domains to exclude, e.g., sales, legal, senior/director if junior).
   - **Contract & hours:** Full-time, part-time, working student (e.g., max 20h/week), internship, freelance, or fellowship?
   - **Locations & remote:** Preferred cities, countries, remote/hybrid preference, and whether location is strict.
   - **Languages & work authorization:** Real CEFR levels (e.g., English C1, German B1) and notice period / start date / visa note.
   - **Projects & proof:** GitHub/portfolio links, real metrics, and notable projects that may be missing from their old CV.
   - **Blocklist / cooldown:** Companies they already applied to recently or want to skip.
3. Run an initial ATS X-Ray on their existing PDF CV:
   ```sh
   python3 -m pipeline ats-check /path/to/their-cv.pdf
   ```
   Show them any layout hazards (multi-column traps, scanned PDFs, missing contact fields, garbled glyphs) immediately.
4. Write their verified `local/facts.json` and `local/search.yaml`, then confirm both files with the user before running discovery or tailoring.
