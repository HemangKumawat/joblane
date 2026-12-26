# Security

Please report vulnerabilities privately through this repository's GitHub **Security → Advisories → Report a vulnerability** form. Maintainers must enable private vulnerability reporting in the repository's security settings before publishing. If the form is unavailable, do not post exploit details publicly; wait until a private reporting channel is available.

Include the affected version and operating system, a short explanation, and a reproduction using invented data. Do not attach real CVs, API keys, AI login files, phone QR codes, launch URLs or full private logs.

Only the latest release receives security fixes. Until a release is published, this is development software. The local terminal runs with your OS user's permissions. Remote multi-account mode is an advanced, synthetic test option rather than a hosted service for untrusted users. Phone access must remain on a private network with trusted HTTPS.

## Scope and assets

This threat model describes the shipped local workspace and optional paired-phone access. Multi-account mode is a synthetic development preview: use invented data only. It is not a service ready to host unrelated people or real CVs. Its mock AI makes no external provider requests; production worker VMs, protected networking and the operator's privacy arrangements remain release gates.

Protect CVs, contact details, confirmed facts, job descriptions, saved jobs, documents, tracking notes, message drafts, receipts, API secrets, CLI login files, launch links and phone sessions. Treat job postings, recruiter replies, downloaded documents and AI output as untrusted input. The OS account, separately installed tools and any paired phone are trusted with access to the workspace.

## Trust boundaries and limits

| Boundary | Protection in the app | Remaining exposure |
| --- | --- | --- |
| Other websites → local workspace | Loopback binding, Host/Origin and Fetch Metadata checks, private launch credentials, and an additional proof for API and terminal requests. UI responses restrict scripts and framing. | A leaked launch link grants access, and restarting does not change it; only the browser cookie is new each run. To invalidate a leaked link, run `joblane stop`, delete the `launch-token` file in the state folder ([locations](docs/local-development.txt)), then start Joblane again for a new link. A program running as the same OS user can read local credentials and files. Do not publish the listener or expose it through a public tunnel. |
| One account → another in the preview | Authenticated owner-scoped loads, serialized mutations, and foreign-record 404 responses. | The preview is not a production tenant-isolation or VM boundary. |
| Browser UI → shell | Authenticated WebSocket and origin checks; bounded frames and input. | The terminal executes commands with the OS user's permissions and normal network access. A trusted terminal command can still destroy or disclose data. |
| Phone → computer | Access is off after every startup. Pairing requires a single-use QR that expires in two minutes; sessions can be revoked. Trusted HTTPS and a private network are required. | A paired phone can read documents and use the same shell. Do not pair someone else's phone, enable a public funnel, or forward a router port. |
| Untrusted document/posting → application | Bounded PDF input, local parsing, posting-instruction filtering, and separate supplied facts. Documents require review and approval before the separate Send action; edits clear approval. | Filtering is heuristic. A recognized ATS hostname is only a label, not permission or a safety guarantee. Real employer sites remain manual; robot filling is limited to owned invented demo forms. |
| Local text → an AI provider | Explicitly connected user account/key, fixed provider adapters, request limits, no provider or paid fallback. | Text leaves the computer under the provider's terms and billing. Separately installed terminal AI tools have their own capabilities, prompts and network access. |

### AI is not generally constrained to excerpts

Tailoring is extractive: the provider selects source-line indices, and the app builds suggestions from exact excerpts of the supplied CV and typed facts (`src/application_flow.rs`). Suggestions do not rewrite the uploaded PDF and need review before use.

AI follow-up and thank-you drafts use the same index-only check (`src/application_drafts.rs`): the provider picks whole sentences from the saved cover, answers and facts, and the app places them between fixed template sentences. The general `/api/ai` endpoint forwards **any 1–2000 byte prompt** to the connected provider; it does not enforce an extractive-only prompt or response (`src/terminal.rs`, `src/worker_server.rs`, `src/ai.rs`). Do not assume that every AI request is factual, private, offline or protected from prompt injection. Terminal rules are instructions to the user's AI, not an enforcement sandbox. Proposed facts enter My profile only after the person confirms them in the app.

### Encryption and plaintext copies

Stored API secrets and vault-protected application/profile/saved-job payloads use **AES-256-GCM**, with fresh nonces (`src/keys.rs`, `src/vault.rs`). Encryption keys are in separate private per-user files outside backups. This is payload encryption, not whole-disk or whole-database encryption; metadata and terminal home files are not all encrypted by the vault. Someone able to read both the keys and state as the OS user can decrypt them.

**Prepare in terminal** writes plaintext copies of saved or sent cover text, answers, confirmed facts and a filtered interview brief. Proposed facts and CLI sign-in files can also be plaintext. Application deletion removes its live context folder; account deletion removes its terminal home and live encrypted records/keys. Destroying keys alone does not erase plaintext copies. Existing private exports and backups can retain data; exports exclude API secret values but can include terminal CLI credentials. Keep exports and backups private and revoke provider credentials separately. Stopping or ordinary uninstall preserves saved data.

### Terminal sandbox

The terminal is **unsandboxed by default**. On Linux only, `JOBLANE_SANDBOX=1` requires bubblewrap and restricts the shell's filesystem view and capabilities. It still binds the saved home writable and explicitly uses `--share-net`: **the network is shared** (`src/pty.rs`). It cannot prevent an allowed tool from sending accessible data over the network. On macOS and Windows this flag does not sandbox the terminal. The browser's separate Chromium sandbox does not sandbox shell commands.

## Outbound requests

- **Find jobs** is local-mode only and off by default. Enabling it and searching sends the search words, IP address and app version to **freehire.me**, a third party under its own terms. Searches are not saved; results are kept only when explicitly saved as jobs.
- **Check for updates** contacts GitHub only when clicked on the computer, revealing the IP and app version. It displays an install command; it never downloads or runs an installer. It is unavailable to phone sessions and multi-account mode.
- Optional AI and terminal CLI sign-in contact the user's chosen providers. Installing a CLI contacts its distributor. On Linux x86_64 without an installed Chrome, Edge or Chromium (and no `CHROMIUM_PATH`), the first browser use (a robot, CAPTCHA or demo-posting run) automatically downloads a pinned, SHA-256-checked Chrome headless shell from Google (storage.googleapis.com); other platforms never download a browser. Official CAPTCHA demos contact their vendors.
- There is no central Joblane workspace or telemetry. Private phone access relies on the user's chosen HTTPS/network setup.

## Release integrity and verification

Installers compare the executable with a SHA-256 file downloaded from the same release location. **SHA-256 gives integrity only, not authenticity**: someone who replaces both files can provide a matching checksum. Release artifacts are not signed. Trust in the release account, HTTPS delivery and build process is still required.

`bash scripts/check.sh` uses `--offline --locked` for Cargo steps, but **the full check is not offline**: browser tests load official reCAPTCHA, hCaptcha and Turnstile test widgets from the internet. The separate cargo-deny job checks advisories, bans and sources; a green check.sh does not mean that the advisory job is green. Local workflow validation is not proof that GitHub-hosted workflows have run.

### Known open dependency advisories

The locked dependency set still has the following findings from the dependency audit, checked against RustSec on 20 October 2026:

| Dependency | Open finding | Required follow-up |
| --- | --- | --- |
| `ttf-parser` 0.25.1 | [RUSTSEC-2026-0192](https://rustsec.org/advisories/RUSTSEC-2026-0192.html): unmaintained, no patched version. | Replace the parser through the dependency chain. |
| `zip` 4.6.1 | [RUSTSEC-2026-0367](https://rustsec.org/advisories/RUSTSEC-2026-0367.html), [0368](https://rustsec.org/advisories/RUSTSEC-2026-0368.html), [0369](https://rustsec.org/advisories/RUSTSEC-2026-0369.html): unsafe archive-extraction permissions/symlink handling. | Upgrade to zip 9.x and verify the affected consumers. |

The app does **not** call `ZipArchive::extract` or the stream extraction API. Its browser installer checks a pinned archive hash, validates enclosed paths, rejects symlinks, caps expanded size and masks Unix permissions while copying entries (`src/browser_install.rs`). This limits exposure to those extraction paths; it does not remove the advisories. The separate **cargo-deny job remains red until the zip 9.x upgrade and a ttf-parser replacement land**. Do not suppress these findings or describe this dependency set as advisory-clean.
