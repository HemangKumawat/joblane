'use strict';
const term = new Terminal({cursorBlink:true,scrollback:1000,screenReaderMode:true});
const fit = new FitAddon.FitAddon();
term.loadAddon(fit);
term.open(document.getElementById('terminal'));
const status = document.getElementById('status'), reconnect = document.getElementById('reconnect');
let socket, replaying = false;
function size() {
  fit.fit();
  if (socket?.readyState === WebSocket.OPEN) socket.send('1'+JSON.stringify({columns:Math.min(500,Math.max(2,term.cols)),rows:Math.min(300,Math.max(2,term.rows))}));
}
function connect() {
  if (socket) term.reset();
  reconnect.hidden = true;
  const proof = sessionStorage.getItem('joblane-local'), phone = localStorage.getItem('joblane-phone');
  const protocols = ['tty'];
  if(proof)protocols.push('joblane.'+proof);
  if(phone)protocols.push('joblanephone.'+phone);
  socket = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://')+location.host+'/terminal/ws',protocols);
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => {status.textContent='Shell connected · reload keeps this session';size();term.focus();};
  socket.onmessage = event => {
    const bytes = new Uint8Array(event.data);
    if (bytes[0] === 48) term.write(bytes.subarray(1));
    // Replayed history: its terminal queries were answered when first shown.
    else if (bytes[0] === 50) { replaying = true; term.write(bytes.subarray(1), () => { replaying = false; }); }
  };
  socket.onerror = () => {status.textContent='Connection failed. Reopen the app launch URL if access expired.';};
  socket.onclose = () => {status.textContent='Shell exited or disconnected. Open shell to reconnect or start a new shell.';reconnect.hidden=false;};
}
function sendData(data) {
  if (replaying || socket?.readyState !== WebSocket.OPEN) return;
  const bytes = new TextEncoder().encode(data);
  for (let offset=0; offset<bytes.length; offset+=4096) {
    const chunk=bytes.subarray(offset,offset+4096), frame=new Uint8Array(chunk.length+1);
    frame[0]=48; frame.set(chunk,1); socket.send(frame);
  }
}
term.onData(sendData);
document.getElementById('phone-command').onsubmit=event=>{event.preventDefault();const input=document.getElementById('shell-text');sendData(input.value+'\r');input.value='';};
for(const button of document.querySelectorAll('[data-key]'))button.onclick=()=>{sendData(JSON.parse('"'+button.dataset.key+'"'));term.focus();};
document.getElementById('focus-keyboard').onclick=()=>term.focus();
window.visualViewport?.addEventListener('resize',size);
new ResizeObserver(size).observe(document.getElementById('terminal'));
reconnect.addEventListener('click',connect);
connect();
