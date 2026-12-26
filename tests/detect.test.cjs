'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path'),root=path.resolve(__dirname,'..');
const {classify}=require('node:vm').runInNewContext(fs.readFileSync(root+'/src/browser_dom.js','utf8'));
for (const [name, sig, expected] of [
  ['reCAPTCHA', { selectors:['g-recaptcha'] }, 'reCAPTCHA'],
  ['hCaptcha', { scripts:['https://js.hcaptcha.com/1/api.js'] }, 'hCaptcha'],
  ['Turnstile', { selectors:['cf-turnstile'] }, 'Cloudflare Turnstile'],
  ['hCaptcha widget', { selectors:['h-captcha'] }, 'hCaptcha'],
  ['reCAPTCHA script only', { scripts:['https://www.google.com/recaptcha/api.js'] }, 'reCAPTCHA'],
  ['Turnstile script only', { scripts:['https://challenges.cloudflare.com/turnstile/v0/api.js'] }, 'Cloudflare Turnstile'],
  ['Cloudflare challenge header', { headers:{'cf-mitigated':'challenge'} }, 'Cloudflare check'],
  ['emailed code', { text:'Enter the code we emailed you' }, 'Email verification code'],
  ['ordinary form', { text:'Your name, email, work experience' }, null],
  ['solved reCAPTCHA token clears it', { selectors:['g-recaptcha'], scripts:['https://www.google.com/recaptcha/api.js'], tokens:{recaptcha:true} }, null],
  ['solved hCaptcha token clears it', { selectors:['h-captcha'], tokens:{hcaptcha:true} }, null],
  ['solved Turnstile token clears it', { selectors:['cf-turnstile'], tokens:{turnstile:true} }, null],
  ['another vendor token does not clear hCaptcha', { selectors:['h-captcha'], tokens:{recaptcha:true} }, 'hCaptcha'],
  ['owned marker still gates after a vendor token', { selectors:['human-check','g-recaptcha'], tokens:{recaptcha:true} }, 'Human verification'],
]) test(name, () => assert.equal(classify(sig), expected));
