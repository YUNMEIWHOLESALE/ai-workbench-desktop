// Lists every sentence the window can show that a language table does not have.  node ui/i18n-check.mjs
import fs from 'node:fs';
const dir = new URL('.', import.meta.url);
const read = f => fs.readFileSync(new URL(f, dir), 'utf8');
const I18N = new Function(`${read('i18n.js').split('const LANG =')[0]}; return I18N;`)();
const keys = new Set();
// sentences passed to t('…') in the code
for (const m of read('app.js').matchAll(/\bt\('((?:[^'\\]|\\.)+)'/g)) keys.add(m[1]);
// sentences written in the page: text between tags, and the three attributes that are shown to people
const html = read('index.html').split('<body>')[1];
for (const m of html.matchAll(/>([^<>]+)</g)) { const s = m[1].trim(); if (s) keys.add(s); }
for (const m of html.matchAll(/(?:placeholder|title|aria-label)="([^"]+)"/g)) keys.add(m[1]);
// words the Rust side hands over that are shown as they are
for (const s of ['工作台', '終端機', '桌面 App', '沒有指定專案', '寫的', '提到的', 'Antigravity 桌面版']) keys.add(s);
const han = /[\u4e00-\u9fff]/; let bad = 0;
for (const [lang, table] of Object.entries(I18N)) {
  const miss = [...keys].filter(k => han.test(k) && !(k in table));
  const stale = Object.keys(table).filter(k => !keys.has(k));
  const holes = Object.entries(table).filter(([k, v]) => (k.match(/\{\w+\}/g) || []).some(h => !v.includes(h))).map(([k]) => k);
  console.log(`${lang}: ${Object.keys(table).length} sentences, ${miss.length} missing, ${stale.length} unused, ${holes.length} with a value left out`);
  for (const k of miss) console.log(`  missing: ${k}`);
  for (const k of stale) console.log(`  unused:  ${k}`);
  for (const k of holes) console.log(`  value left out: ${k}`);
  bad += miss.length + holes.length;
}
process.exit(bad ? 1 : 0);
