// These functions execute inside the owned page through CDP; there is no JS runtime worker.
({
  detect() {
    const visible=el=>!!(el.getClientRects().length&&getComputedStyle(el).visibility!=='hidden');
    if(document.querySelector('section.verified'))return null;
    const selectors=[...document.querySelectorAll('[data-human-check],.g-recaptcha,.h-captcha,.cf-turnstile')].filter(visible).flatMap(el=>[...(el.hasAttribute('data-human-check')?['human-check']:[]),...el.classList]);
    return this.classify({selectors,scripts:[...document.scripts].map(s=>s.src),text:document.body.innerText,tokens:Object.fromEntries([['recaptcha','g-recaptcha-response'],['hcaptcha','h-captcha-response'],['turnstile','cf-turnstile-response']].map(([k,n])=>{const fields=[...document.getElementsByName(n)];return[k,fields.length>0&&fields.every(f=>f.value.trim()!=='')];}))});
  },
  classify({selectors=[],scripts=[],text='',headers={},tokens={}}) {
    const joined=scripts.join(' ').toLowerCase();
    if(!tokens.recaptcha&&(selectors.includes('g-recaptcha')||/recaptcha/.test(joined)))return 'reCAPTCHA';
    if(!tokens.hcaptcha&&(selectors.includes('h-captcha')||/hcaptcha\.com/.test(joined)))return 'hCaptcha';
    if(!tokens.turnstile&&(selectors.includes('cf-turnstile')||/challenges\.cloudflare\.com\/turnstile/.test(joined)))return 'Cloudflare Turnstile';
    if(headers['cf-mitigated']||/cf_chl_prog|cf-spinner|jschl_vc/i.test(text))return 'Cloudflare check';
    if(/enter.{0,30}(code|otp)|code.{0,40}(emailed|sent)|one.time (code|password)/i.test(text))return 'Email verification code';
    if(selectors.includes('human-check')||/verify (you are|that you)|human verification/i.test(text))return 'Human verification';
    return null;
  },
  prepare(app) {
    const input=app.input;
    for(const k of ['name','email','phone','cover','answers']){const el=document.getElementById(k);el.value=input.fields[k]??input[k];el.dispatchEvent(new Event('input',{bubbles:true}));}
    const bytes=Uint8Array.from(atob(input.cv_base64),c=>c.charCodeAt(0));
    const transfer=new DataTransfer();transfer.items.add(new File([bytes],input.filename,{type:'application/pdf'}));
    document.querySelector('#cv').files=transfer.files;document.querySelector('#cv').dispatchEvent(new Event('change',{bubbles:true}));
  },
  async validate(app,hash) {
    if(hash!==app.hash)throw Error('Stale approval');
    const file=document.querySelector('#cv').files[0];
    const sha=file&&Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',await file.arrayBuffer())),b=>b.toString(16).padStart(2,'0')).join('');
    const fields=Object.fromEntries(['name','email','phone','cover','answers'].map(k=>[k,document.getElementById(k).value]));
    for(const [k,v] of Object.entries(fields))if(v!==(app.input.fields[k]??app.input[k]))throw Error('Answers changed');
    if(file?.name!==app.input.filename||sha!==app.cv_hash)throw Error('Attachment changed');
    return{hash,fields,filename:file.name,cv_hash:sha};
  }
})
