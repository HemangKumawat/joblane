'use strict';
// Minimal, valid synthetic PDF fixtures generated in memory. No personal source files.
// extra: raw content-stream operators appended after the lines (two-column and font-split layouts).
// A nested lines array emits multiple pages, sharing the same fonts and page size.
function pdf(lines, scanned=false, extra='', variant='') {
  const pages=Array.isArray(lines[0])?lines:[lines];lines=pages[0];
  const escape=s=>s.replace(/[\\()]/g,'\\$&').replaceAll('–','\\226').replaceAll('—','\\227');
  let content=scanned?'q 400 0 0 500 50 200 cm /Im1 Do Q':`BT /F1 12 Tf 50 780 Td 18 TL ${lines.map((s,i)=>(i?'T* ':'')+`(${escape(s)}) Tj`).join('\n')} ET\n${extra}`;
  if(variant==='quotes')content=`BT /F1 12 Tf 50 798 Td 18 TL ${lines.map((s,i)=>i%2?`0 0 (${escape(s)}) "`:`(${escape(s)}) '` ).join('\n')} ET`;
  if(variant==='form')content=lines.map((s,i)=>`q 1 0 0 1 50 ${780-i*18} cm /Line${i} Do Q`).join('\n');
  const objects=[
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R /F2 7 0 R >> /XObject << /Im1 6 0 R >> >> /Contents 5 0 R >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>',
    `<< /Length ${Buffer.byteLength(content)} >>\nstream\n${content}\nendstream`,
    '<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\nX\nendstream',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>',
  ];
  if(variant==='inherited'){
    objects[1]='<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 4 0 R >> >> >>';
    objects[2]='<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 5 0 R >>';
  }
  if(variant==='form'){
    objects[2]=`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> /XObject << ${lines.map((_,i)=>`/Line${i} ${8+i} 0 R`).join(' ')} >> >> /Contents 5 0 R >>`;
    for(const s of lines){const stream=`BT /F1 12 Tf 0 0 Td (${escape(s)}) Tj ET`;objects.push(`<< /Type /XObject /Subtype /Form /BBox [0 -20 595 20] /Matrix [1 0 0 1 5 7] /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream`);}
  }
  if(variant==='inherited'){
    const stream=lines.map((s,i)=>`BT 50 ${780-i*18} Td (${escape(s)}) Tj ET`).join('\n');
    objects[1]=objects[1].replace('/Font << /F1 4 0 R >>','/Font << /F1 4 0 R >> /XObject << /Inherited 8 0 R >>');
    const invocation='BT /F1 12 Tf ET /Inherited Do';
    objects[4]=`<< /Length ${invocation.length} >>\nstream\n${invocation}\nendstream`;
    objects.push(`<< /Type /XObject /Subtype /Form /BBox [0 0 595 842] /Length ${stream.length} >>\nstream\n${stream}\nendstream`);
  }
  if(pages.length>1){
    const kids=['3 0 R'];
    for(const page of pages.slice(1)){
      const id=objects.length+1,stream=`BT /F1 12 Tf 50 780 Td 18 TL ${page.map((s,i)=>(i?'T* ':'')+`(${escape(s)}) Tj`).join('\n')} ET`;
      kids.push(`${id} 0 R`);
      objects.push(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents ${id+1} 0 R >>`,
        `<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream`);
    }
    objects[1]=`<< /Type /Pages /Kids [${kids.join(' ')}] /Count ${pages.length} >>`;
  }
  let body='%PDF-1.4\n';const offsets=[0];
  for(let i=0;i<objects.length;i++){offsets.push(Buffer.byteLength(body));body+=`${i+1} 0 obj\n${objects[i]}\nendobj\n`;}
  const xref=Buffer.byteLength(body);
  body+=`xref\n0 ${objects.length+1}\n0000000000 65535 f \n`+offsets.slice(1).map(n=>String(n).padStart(10,'0')+' 00000 n \n').join('')+`trailer\n<< /Size ${objects.length+1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(body);
}
const lines=['Alex Example','alex@example.invalid','+49 (0) 30 1234 5678','Experience','2022 - 2025','Research assistant at Example Laboratory','Python microscopy and documentation','Education','2020 - 2022','MSc Synthetic Science','Skills','Python microscopy documentation teamwork'];
module.exports={pdf,lines};
