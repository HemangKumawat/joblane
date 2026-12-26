# Prompt 04 — Independent Evidence & ATS QA Gate (Pre-Submission)

Never hand a tailored CV or cover letter to a user as "ready" until it passes both automated QA and an honest evidence check.

1. Run the deterministic QA gate (anti-hallucination + placeholder + slop + ATS PDF round-trip check):
   ```sh
   python3 -m pipeline qa-check \
     --facts local/facts.json \
     --tailor local/drafts/<slug>/tailor.json \
     --pdf local/drafts/<slug>/cv.pdf \
     --cover local/drafts/<slug>/cover_letter.txt \
     --jd local/drafts/<slug>/jd.txt
   ```
2. Verify `verdict == "APPLY-READY"`. If `NEEDS-EDIT`:
   - Remove any unverified skill or confirm real evidence with the user first.
   - Replace any `[Placeholder]`, `TODO`, or generic cliché phrase.
   - Fix any PDF layout/extraction miss so contact details, employers, degrees, and >=80% of selected skills survive PDF text extraction cleanly.
3. Present the verified pack (`cv.pdf`, `cover_letter.txt`, and any custom application answers) to the human for **manual review and submission** on the employer's site (never auto-apply on LinkedIn or bypass CAPTCHAs).
4. Once the user submits, log the application locally:
   ```sh
   python3 -m pipeline track add \
     --company "<Company>" --role "<Role>" --url "<URL>" --stage applied
   ```
