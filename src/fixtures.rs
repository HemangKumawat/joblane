use axum::{
    Form, Router,
    extract::Path,
    response::Html,
    routing::{get, post},
};
use std::collections::HashMap;
static WS_HANDSHAKES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub const SCENARIOS: &[&str] = &[
    "challenge",
    "recaptcha",
    "hcaptcha",
    "turnstile",
    "email",
    "none",
    "popup",
    "redirect",
    "websocket",
    "websocket-frame",
    "websocket-worker",
    "history",
    "failure",
    "second-tab",
    "vendor-recaptcha",
    "vendor-hcaptcha",
    "vendor-turnstile",
];

// Official vendor test keys: the real widget, documented for automated testing; no real site.
const VENDORS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "vendor-recaptcha",
        "Google reCAPTCHA v2",
        "https://www.google.com/recaptcha/api.js",
        "g-recaptcha",
        "6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI",
    ),
    (
        "vendor-hcaptcha",
        "hCaptcha",
        "https://js.hcaptcha.com/1/api.js",
        "h-captcha",
        "10000000-ffff-ffff-ffff-000000000001",
    ),
    (
        "vendor-turnstile",
        "Cloudflare Turnstile (forced interactive)",
        "https://challenges.cloudflare.com/turnstile/v0/api.js",
        "cf-turnstile",
        "3x00000000000000000000FF",
    ),
];

pub fn router() -> Router {
    Router::new()
        .merge(crate::application_fixtures::router())
        .route("/fixture/{scenario}", get(form))
        .route("/submit", post(submit))
        .route(
            "/socket",
            get(|| async {
                WS_HANDSHAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                axum::http::StatusCode::BAD_REQUEST
            }),
        )
        .route(
            "/ws-handshakes",
            get(|| async {
                WS_HANDSHAKES
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .to_string()
            }),
        )
        .route(
            "/aux",
            get(|| async {
                Html("<body style='background:#ff0000'><h1>SECOND PAGE — NEVER SHOW</h1></body>")
            }),
        )
}

async fn form(Path(scenario): Path<String>) -> Html<String> {
    if !SCENARIOS.contains(&scenario.as_str()) {
        return Html("Unknown owned fixture".into());
    }
    let class = match scenario.as_str() {
        "recaptcha" => "g-recaptcha",
        "hcaptcha" => "h-captcha",
        "turnstile" => "cf-turnstile",
        _ => "human-check",
    };
    let vendor = VENDORS.iter().find(|v| v.0 == scenario);
    let challenge = if scenario == "none" {
        String::new()
    } else if let Some((_, name, script, class, key)) = vendor {
        // The script loads only when the gate is revealed, like a later-step check on a real form.
        format!(
            "<section hidden data-vendor-script='{script}'><h2>One quick check</h2><p>Official {name} test key. No real application.</p><div class='{class}' data-sitekey='{key}' data-callback='vendorSolved' data-expired-callback='vendorExpired'></div><p id='check-message' role='status'></p></section>"
        )
    } else if scenario == "email" {
        "<section hidden data-human-check><h2>Enter the code we emailed you</h2><p>Local simulation. The test code is <strong>246810</strong>.</p><label>Verification code<input id='code' autocomplete='one-time-code' inputmode='numeric'></label><button type='button' id='verify'>Verify code</button><p id='check-message' role='status'></p></section>".into()
    } else {
        format!(
            "<section hidden data-human-check class='{class}'><h2>Human verification</h2><p>Owned simulation of {scenario}. No external CAPTCHA service.</p><label class='check'><input type='checkbox' id='human'> I am the person reviewing this form</label><p id='check-message' role='status'></p></section>"
        )
    };
    Html(format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><title>Owned application fixture</title>
<style>body{{margin:0;background:#f2f1eb;color:#213e35;font:18px system-ui}}main{{max-width:650px;margin:40px auto;padding:32px;background:white;border:1px solid #d6ddd5;border-radius:12px}}h1{{font-size:32px}}label{{display:block;margin:16px 0}}input:not([type=checkbox]){{display:block;width:90%;padding:12px;font:inherit}}section{{padding:20px;background:#edf3ec;border:1px solid #afbfae;margin:20px 0}}button{{background:#214b3b;color:white;border:0;padding:14px 22px;font:inherit;border-radius:6px}}.check input{{width:22px;height:22px}}:focus-visible{{outline:3px solid #bd732b}}footer{{margin-top:500px}}</style>
<main><small>LOCAL TEST · NO REAL APPLICATION</small><h1>Research assistant</h1><p>Example Laboratory · Owned application form</p>
<form action="/submit" method="post"><label>Your name<input name="name" id="name" required></label><label>Email<input name="email" id="email" type="email" required></label>
{challenge}<button id="submit" type="submit" disabled>Submit test application</button></form><footer id="footer">End of owned test form</footer></main>
<script>
const scenario={scenario:?}; let verified=scenario==='none'; window.submissionAttempts=0;
const button=document.querySelector('#submit');button.disabled=!verified;
// Reveal the simulated gate after preparation, exactly where automation must stop.
document.querySelectorAll('#name,#email').forEach(el=>el.addEventListener('input',()=>{{const gate=document.querySelector('section');if(!gate)return;gate.hidden=!(document.querySelector('#name').value&&document.querySelector('#email').value);
if(!gate.hidden&&gate.dataset.vendorScript&&!document.querySelector('script[data-vendor]')){{const s=document.createElement('script');s.src=gate.dataset.vendorScript;s.async=true;s.dataset.vendor='';document.head.append(s);}}}}));
function vendorSolved(){{verified=true;button.disabled=false;document.querySelector('#check-message').textContent='Verified. Return to Joblane and choose Resume.';}}
function vendorExpired(){{verified=false;button.disabled=true;document.querySelector('#check-message').textContent='The check expired. Solve it again.';}}
function solve(ok){{document.querySelector('#check-message').textContent=ok?'Verified. Return to Joblane and choose Resume.':'Verification failed. Cancel or use the native browser fallback.';if(ok){{verified=true;document.querySelector('[data-human-check]').removeAttribute('data-human-check');document.querySelector('section').className='verified';button.disabled=false;}}}}
document.querySelector('#human')?.addEventListener('change',e=>solve(e.target.checked&&scenario!=='failure'));
document.querySelector('#verify')?.addEventListener('click',()=>solve(document.querySelector('#code').value==='246810'));
document.querySelector('form').addEventListener('submit',e=>{{window.submissionAttempts++;if(!verified)e.preventDefault();}});
if(scenario==='popup')setTimeout(()=>window.open('/aux','unexpected'),1200);
if(scenario==='redirect')setTimeout(()=>location.href='/aux',1200);
if(scenario==='websocket')setTimeout(()=>{{try{{new WebSocket('ws://'+location.host+'/socket');}}catch{{}}}},1200);
if(scenario==='websocket-frame')setTimeout(()=>{{const f=document.createElement('iframe');document.body.append(f);try{{new f.contentWindow.WebSocket('ws://'+location.host+'/socket');}}catch{{}}}},1200);
if(scenario==='websocket-worker')setTimeout(()=>new Worker(URL.createObjectURL(new Blob(['new WebSocket('+JSON.stringify('ws://'+location.host+'/socket')+');'],{{type:'text/javascript'}}))),1200);
if(scenario==='history')setTimeout(()=>history.back(),1200);
</script></html>"#
    ))
}

async fn submit(Form(fields): Form<HashMap<String, String>>) -> Html<&'static str> {
    if fields.get("name").map(String::as_str) != Some("Alex Example")
        || fields.get("email").map(String::as_str) != Some("alex@example.invalid")
    {
        return Html("<h1>Fixture rejected changed synthetic identity</h1>");
    }
    // A vendor widget posts its response token with the form; an empty one means the check was skipped.
    if [
        "g-recaptcha-response",
        "h-captcha-response",
        "cf-turnstile-response",
    ]
    .iter()
    .any(|k| fields.get(*k).is_some_and(|v| v.trim().is_empty()))
    {
        return Html("<h1>Fixture rejected an unsolved check</h1>");
    }
    Html(
        "<!doctype html><html lang='en'><meta charset='utf-8'><title>Test confirmation</title><body style='font:22px system-ui;background:#eef3ed;color:#214b3b;padding:70px'><small>LOCAL SYNTHETIC RECEIPT</small><h1 data-confirmation>Application received</h1><p>Example Laboratory has received Alex Example’s test application.</p><p>There was no real job application.</p></body></html>",
    )
}
