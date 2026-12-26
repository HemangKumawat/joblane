'use strict';
// Append-only synthetic release regressions; the original twelve PDFs remain frozen.
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto');
const {pdf,lines}=require('../../tests/synthetic-pdf.cjs');
const directory=path.resolve(__dirname,'../../tests/rrsi');
const cases=JSON.parse(fs.readFileSync(directory+'/corpus.json'));
for(const split of ['train','holdout'])for(const [index,variant] of ['form','quotes','inherited'].entries()){
  const id=`${split}-${String(index+7).padStart(2,'0')}-${variant}`;
  const name=split==='train'?'Robin Fiction':'Casey Invented',email=split==='train'?'robin@example.invalid':'casey@example.invalid';
  const text=lines.map(s=>s.replace('Alex Example',name).replace('alex@example.invalid',email));
  const bytes=pdf(text,false,'',variant);
  fs.writeFileSync(directory+'/'+id+'.pdf',bytes);
  const row={id,split,layout:variant,german:false,pdf_sha256:crypto.createHash('sha256').update(bytes).digest('hex'),text:text.join('\n'),fields:{name,email,phone:'+49 (0) 30 1234 5678',sections:['Experience','Education','Skills'],dates:['2022 - 2025','2020 - 2022']}};
  const previous=cases.findIndex(c=>c.id===id);
  if(previous===-1)cases.push(row);else cases[previous]=row;
}
fs.writeFileSync(directory+'/corpus.json',JSON.stringify(cases,null,2)+'\n');
