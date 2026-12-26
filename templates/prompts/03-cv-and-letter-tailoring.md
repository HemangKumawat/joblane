# Prompt 03 — Grounded CV & Cover Letter Tailoring

For each shortlisted role the user approves:

1. Save the full job posting text to `local/drafts/<slug>/jd.txt`.
2. Run the **ATS X-Ray + Keyword Gap** against the user's current CV and `local/facts.json`:
   ```sh
   python3 -m pipeline ats-check local/cvs/base_cv.pdf \
     --jd local/drafts/<slug>/jd.txt \
     --facts local/facts.json
   ```
   (Or run `joblane check local/cvs/base_cv.pdf local/drafts/<slug>/jd.txt` if the Rust binary is installed.)
3. Inspect the three keyword buckets:
   - `matched_in_cv`: keep visible.
   - `in_facts_not_in_cv`: **free wins** — surface these verified facts/skills in `tailor.json`.
   - `missing_everywhere`: genuine gaps — ask the user whether they actually have real experience before ever adding a term. **Never invent skills, dates, titles, or metrics.**
4. Create `local/drafts/<slug>/tailor.json` (following `templates/tailor.example.json`):
   - Tailor `headline`, `summary`, ordered `skills`, and bullet phrasing strictly using evidence from `local/facts.json`.
   - Write a crisp, concrete `local/drafts/<slug>/cover_letter.txt` (plain language, zero AI buzzword clichés, zero placeholders).
5. Render an ATS-safe single-column PDF:
   ```sh
   python3 -m pipeline render-cv \
     --facts local/facts.json \
     --tailor local/drafts/<slug>/tailor.json \
     --out local/drafts/<slug>/cv.pdf
   ```
6. Proceed to `04-evidence-qa-review.md` before presenting the pack to the human.
