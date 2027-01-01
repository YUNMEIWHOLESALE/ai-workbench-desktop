'use strict';
// The window: a list on the left, one or two conversations in the middle, what the active one made on the right.
// It only asks the Rust side for data and actions; it never reads a file or starts a program itself.
const invoke = window.__TAURI__.core.invoke;
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const saved = (k, d) => localStorage.getItem(k) ?? d;

const newPane = () => ({ cur: null, msgs: [], offset: null, cut: false, draft: null, want: null, run: { running: false, queued: 0, error: null }, told: '' });
const S = {
  convs: [], machines: [], accounts: [], here: '',
  filter: 'all', tool: '', q: '', shut: new Set(), group: saved('group', 'project') === 'machine' ? 'machine' : 'project',
  layout: ['one', 'cols', 'rows', 'grid'].includes(saved('layout', 'one')) ? saved('layout', 'one') : 'one',
  panes: [newPane(), newPane(), newPane(), newPane()], act: 0,
  tab: 'docs', doc: null,
};
const TOOL = { claude: 'Claude', codex: 'Codex', agy: 'Gemini' };
// What people call each computer. The short names stay as the keys everything else uses.
// what people see instead of a computer's name: the owner's labels (config.json here, machines.json for the others)
const nm = x => (S.machines.find(m => m.name === x) || {}).label || x;
const LETTER = { claude: 'C', codex: 'X', agy: 'G' };
const STATE = { busy: t('進行中'), open: t('等你'), closed: t('已關') };
const icon = t => `<i class="ic ${t}" title="${TOOL[t] || t}">${LETTER[t] || '?'}</i>`;
const shownPanes = () => (S.layout === 'one' ? [0] : S.layout === 'grid' ? [0, 1, 2, 3] : [0, 1]);
const P = () => S.panes[S.act];

// ---------------------------------------------------------------- small helpers
function ago(ms) {
  const m = Math.max(0, Math.round((Date.now() - ms) / 60000));
  return m < 1 ? t('剛剛') : m < 60 ? t('{n} 分鐘前', { n: m }) : m < 1440 ? t('{n} 小時前', { n: Math.round(m / 60) }) : t('{n} 天前', { n: Math.round(m / 1440) });
}
const clock = iso => { const d = new Date(iso); return Number.isNaN(d.getTime()) ? '' : `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`; };
const base = p => String(p).split(/[\\/]/).pop();

// Enough Markdown to read an answer: code, bold, headings, lists, tables. Everything is escaped first.
function inline(s) {
  return esc(s).replace(/`([^`]+)`/g, '<code>$1</code>').replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>');
}
function md(text) {
  const out = []; const lines = String(text).split('\n'); let i = 0; let para = [];
  const flush = () => { if (para.length) { out.push(`<p>${para.map(inline).join('<br>')}</p>`); para = []; } };
  while (i < lines.length) {
    const l = lines[i];
    if (/^\s*```/.test(l)) {
      flush(); const code = []; i++;
      while (i < lines.length && !/^\s*```/.test(lines[i])) code.push(lines[i++]);
      out.push(`<pre><code>${esc(code.join('\n'))}</code></pre>`); i++; continue;
    }
    if (/^\s*\|.*\|\s*$/.test(l)) {
      flush(); const rows = [];
      while (i < lines.length && /^\s*\|.*\|\s*$/.test(lines[i])) rows.push(lines[i++]);
      const cells = r => r.trim().replace(/^\||\|$/g, '').split('|').map(c => c.trim());
      const body = rows.filter(r => !/^\s*\|[\s:|-]+\|\s*$/.test(r));
      out.push(`<table>${body.map((r, n) => `<tr>${cells(r).map(c => (n === 0 && rows.length > body.length ? `<th>${inline(c)}</th>` : `<td>${inline(c)}</td>`)).join('')}</tr>`).join('')}</table>`); continue;
    }
    const h = /^#{1,6}\s+(.*)$/.exec(l);
    if (h) { flush(); out.push(`<h3>${inline(h[1])}</h3>`); i++; continue; }
    if (/^\s*([-*]|\d+\.)\s+/.test(l)) {
      flush(); const items = [];
      while (i < lines.length && /^\s*([-*]|\d+\.)\s+/.test(lines[i])) items.push(lines[i++].replace(/^\s*([-*]|\d+\.)\s+/, ''));
      out.push(`<ul>${items.map(x => `<li>${inline(x)}</li>`).join('')}</ul>`); continue;
    }
    if (!l.trim()) { flush(); i++; continue; }
    para.push(l); i++;
  }
  flush(); return out.join('');
}

// ---------------------------------------------------------------- left: projects, computers, conversations
const by = () => (S.group === 'machine' ? 'machine' : 'project');
function shown() {
  const q = S.q.trim().toLowerCase();
  return S.convs.filter(c => (S.filter === 'all' || c.state === S.filter) && (!S.tool || c.tool === S.tool)
    && (!q || c.title.toLowerCase().includes(q) || c.project.toLowerCase().includes(q) || (c.machine + ' ' + nm(c.machine)).toLowerCase().includes(q)));
}
function drawList() {
  const list = shown(); const groups = new Map(); const k = by(); const other = k === 'machine' ? 'project' : 'machine';
  for (const c of list) { if (!groups.has(c[k])) groups.set(c[k], []); groups.get(c[k]).push(c); }
  // the numbers on the chips count what the other filters leave
  const q = S.q.trim().toLowerCase(); const hit = c => !q || c.title.toLowerCase().includes(q) || c.project.toLowerCase().includes(q) || (c.machine + ' ' + nm(c.machine)).toLowerCase().includes(q);
  const n = (sel, f) => { const b = $(sel + ' b'); if (b) b.textContent = S.convs.filter(c => hit(c) && f(c)).length; };
  const st = c => S.filter === 'all' || c.state === S.filter; const tl = c => !S.tool || c.tool === S.tool;
  for (const t of ['claude', 'codex', 'agy']) n(`#tools [data-tool="${t}"]`, c => c.tool === t && st(c));
  n('#filters [data-f="all"]', tl); for (const s of ['busy', 'open', 'closed']) n(`#filters [data-f="${s}"]`, c => c.state === s && tl(c));
  const open = shownPanes().map(i => S.panes[i].cur?.id);
  const html = [...groups].map(([name, items]) => {
    const busy = items.filter(c => c.state === 'busy').length; const wait = items.filter(c => c.state === 'open').length; const closed = S.shut.has(`${k}:${name}`);
    const local = items.find(c => !c.host && c.cwd);
    const far = k === 'machine' ? S.machines.find(m => m.name === name && !m.here) : null;
    const add = k === 'project' && local ? `<button data-new="${esc(local.cwd)}" title="${esc(t('在「{name}」開新對話', { name }))}">＋</button>` : far ? `<button data-drop="${esc(far.host)}" data-name="${esc(name)}" title="${t('不再顯示這台電腦')}">${t('移除')}</button>` : '';
    return `<div class="proj" data-p="${esc(name)}"><span title="${t('點一下收合或展開')}">${closed ? '▸' : '▾'} ${esc(k === 'machine' ? nm(name) : t(name))}</span><span>${busy ? `${busy} ${t('進行中')} · ` : ''}${wait ? `${wait} ${t('等你')} · ` : ''}${items.length} ${add}</span></div>` + (closed ? '' : items.map(c =>
      `<button draggable="true" class="conv${open[S.act] === c.id || (S.layout === 'one' && open[0] === c.id) ? ' on' : open.includes(c.id) ? ' other' : ''}" data-id="${esc(c.id)}">${icon(c.tool)}<span class="t">${esc(c.title)}</span><i class="dot ${c.state}" title="${STATE[c.state]}"></i><span class="m">${esc(other === 'machine' ? nm(c.machine) : t(c[other]))} · ${esc(t(c.via))} · ${ago(c.updated_ms)}</span></button>`).join(''));
  }).join('');
  $('#list').innerHTML = html || `<div class="empty">${t('沒有符合的對話')}</div>`;
}
function drawFoot() {
  const parts = S.machines.map(m => (m.here ? `${esc(nm(m.name))} ${S.convs.filter(c => !c.host).length}`
    : m.ok ? `${esc(nm(m.name))} ${S.convs.filter(c => c.machine === m.name).length}${m.hidden ? t('（另 {n} 個不顯示名稱）', { n: m.hidden }) : ''}`
      : `<span class="bad">${esc(nm(m.name))} ${esc(m.error || t('還在連'))}</span>`));
  if ($('#foot .addm')) return; // the form to add a computer is open: leave it alone
  $('#foot').innerHTML = `${t('近 3 天')} · ${parts.join(' · ')} · ${t('{time} 更新', { time: new Date().toLocaleTimeString(LANG, { hour12: false }) })} <button class="mini" data-addm>${t('＋ 電腦')}</button>`;
}
async function loadList() {
  try {
    [S.convs, S.machines, S.accounts] = await Promise.all([invoke('conversations', { days: 3 }), invoke('machines'), invoke('accounts')]);
    for (const i of shownPanes()) {
      const p = S.panes[i];
      if (p.want) {
        const got = S.convs.find(c => c.id === p.want);
        if (got) { p.want = null; p.draft = null; await openConv(got.id, i); }
        else { const st = await invoke('status', { id: p.want }); if (!st.running && st.error) { p.want = null; const root = paneEl(i); if (root) $('.talk', root).innerHTML = `<div class="empty">${t('新對話沒有開成：')}${esc(st.error)}</div>`; drawSay(i); } }
      }
      if (p.cur) { const now = S.convs.find(c => c.id === p.cur.id); if (now) { p.cur = now; drawHead(i); drawSay(i); } }
    }
    drawList(); drawFoot();
  } catch (e) { $('#foot').textContent = `${t('讀不到對話清單：')}${e}`; }
}

// ---------------------------------------------------------------- middle: one or two conversations
const paneEl = i => $(`.pane[data-i="${i}"]`);
function buildPanes() {
  const el = $('#panes'); el.className = S.layout;
  if (!shownPanes().includes(S.act)) S.act = 0;
  const one = i => `<section class="pane p${i}${i === S.act ? ' act' : ''}" data-i="${i}"><header class="head" draggable="${S.layout !== 'one'}"></header><div class="talk" aria-live="polite"></div>
    <footer class="say"><div class="note"></div><div class="line"><textarea class="box" rows="2"></textarea><button class="send">${t('送出')}</button><button class="halt" hidden>${t('中斷')}</button></div></footer></section>`;
  el.innerHTML = shownPanes().map(one).join('') + (S.layout === 'cols' || S.layout === 'grid' ? `<div class="vsplit" title="${t('拖拉調整大小，雙擊還原')}"></div>` : '') + (S.layout === 'rows' || S.layout === 'grid' ? `<div class="hsplit" title="${t('拖拉調整大小，雙擊還原')}"></div>` : '');
  el.style.setProperty('--fx', `${saved('fx', '50')}%`); el.style.setProperty('--fy', `${saved('fy', '50')}%`);
  $$('#midbar [data-lay]').forEach(b => b.classList.toggle('on', b.dataset.lay === S.layout));
  for (const i of shownPanes()) { drawHead(i); drawTalk(i, false); drawSay(i); }
}
function drawHead(i) {
  const p = S.panes[i]; const root = paneEl(i); if (!root) return; const head = $('.head', root);
  if (p.draft) {
    // one entry per folder of this computer; a new conversation starts in the folder that is picked
    const host = p.draft.host || ''; const seen = new Set(); const places = S.convs.filter(c => (c.host || '') === host && c.cwd && !seen.has(c.cwd) && seen.add(c.cwd));
    const where = S.machines.filter(m => m.here || (m.ok && m.helper));
    head.innerHTML = `<h1>${t('新對話')}</h1><p><span>${t('選誰來處理、在哪台電腦、哪個專案，寫第一句話後送出')}</span></p>`;
    $('.talk', root).innerHTML = `<div class="pick"><span>${t('誰處理')}</span><div class="who2">${['claude', 'codex', 'agy'].map(t => `<button data-who="${t}" class="${p.draft.tool === t ? 'on' : ''}">${icon(t)}${TOOL[t]}</button>`).join('')}</div>
      ${!host && p.draft.tool !== 'agy' ? `<span>${t('用哪個帳號')}</span><div class="who2"><button data-acct="" class="${p.draft.account ? '' : 'on'}">${t('這台平常用的')}</button>${S.accounts.filter(a => a.tool === p.draft.tool).map(a => `<button data-acct="${esc(a.name)}" class="${p.draft.account === a.name ? 'on' : ''}">${esc(a.name)}</button>`).join('')}<input class="acctname" placeholder="${t('新帳號的名稱')}" maxlength="20"><button data-addacct>${t('＋ 加帳號')}</button></div>` : ''}
      <span>${t('哪台電腦')}</span><div class="who2">${where.map(m => `<button data-host="${esc(m.host)}" class="${m.host === host ? 'on' : ''}">${esc(nm(m.name))}</button>`).join('')}</div>
      <label>${t('專案')}</label><select class="where">${places.map(c => `<option value="${esc(c.cwd)}"${c.cwd === p.draft.cwd ? ' selected' : ''}>${esc(t(c.project))}　${esc(c.cwd)}</option>`).join('')}</select>
      <span>${t('或自己填')}</span><input class="wherepath" placeholder="${t('資料夾的完整路徑（填了就用這個）')}" spellcheck="false">
      <small>${t('新對話會在選的那台電腦、這個資料夾裡開始。別台只列得出近 3 天有對話的專案。它要做需要你同意的動作時，這一版會直接被拒絕並告訴你。')}</small></div>`;
    return;
  }
  const c = p.cur;
  if (!c && p.want) { head.innerHTML = `<h1>${t('新對話')}</h1><p><span>${t('正在開始')}</span></p>`; $('.talk', root).innerHTML = `<div class="empty">${t('已送出，正在開始新對話。幾秒後會出現在左邊並自動打開。')}</div>`; return; }
  if (!c) { head.innerHTML = `<div class="empty" style="padding:8px 0">${t('從左邊選一個對話，或按「＋ 新對話」')}</div>`; return; }
  head.innerHTML = `<h1>${esc(c.title)}</h1><p>${icon(c.tool)}<span class="st ${c.state}">${STATE[c.state]}</span><span>${esc(t(c.project))}</span><span class="tag">${esc(nm(c.machine))}</span>${c.account ? `<span class="tag">${t('帳號：')}${esc(c.account)}</span>` : ''}<span>${esc(t(c.via))}</span><span>${ago(c.updated_ms)}</span></p>`;
}
// Tool calls and their results are steps between two answers: one compact block, each step opens on a click.
function blocks(msgs) {
  const out = []; let steps = null;
  for (const m of msgs) {
    if (m.kind === 'text') { steps = null; out.push({ type: 'msg', m }); continue; }
    if (!steps) { steps = { type: 'steps', list: [] }; out.push(steps); }
    if (m.kind === 'tool') steps.list.push({ tool: m.tool, asked: m.text, result: '' });
    else if (steps.list.length && !steps.list[steps.list.length - 1].result) steps.list[steps.list.length - 1].result = m.text;
  }
  return out;
}
const KEEP = 4; // steps shown before the rest folds away
function blockHtml(b, tool) {
  if (b.type === 'msg') return `<article class="msg ${b.m.role}"><div class="who">${b.m.role === 'user' ? t('你') : TOOL[tool]}${b.m.at ? ` · ${clock(b.m.at)}` : ''}</div><div class="body">${b.m.role === 'user' ? esc(b.m.text) : md(b.m.text)}</div></article>`;
  const step = s => `<details class="step"><summary><span class="n">${esc(s.tool)}</span><span class="a">${esc(s.asked)}</span></summary>${s.result ? `<pre>${esc(s.result)}</pre>` : `<pre>${t('（還沒有結果）')}</pre>`}</details>`;
  const hidden = b.list.length - KEEP;
  return `<div class="steps">${hidden > 0 ? `<details><summary class="more">${t('先做了 {n} 個步驟', { n: hidden })}</summary>${b.list.slice(0, hidden).map(step).join('')}</details>` : ''}${b.list.slice(Math.max(0, hidden)).map(step).join('')}</div>`;
}
function drawTalk(i, keepPlace) {
  const p = S.panes[i]; const root = paneEl(i); if (!root || p.draft) return; const el = $('.talk', root);
  if (!p.cur) { if (!p.want) el.innerHTML = ''; return; }
  const atEnd = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
  el.innerHTML = (p.cut ? `<div class="cut">${t('這個對話很長，只載入最後一段。')}</div>` : '') + (p.msgs.length ? blocks(p.msgs).map(b => blockHtml(b, p.cur.tool)).join('') : `<div class="empty">${t('這個對話還沒有內容。')}</div>`);
  if (!keepPlace || atEnd) el.scrollTop = el.scrollHeight;
}
async function openConv(id, i = S.act) {
  const c = S.convs.find(x => x.id === id); if (!c) return;
  // a conversation is shown once: if the other pane has it, go there
  const twin = shownPanes().find(j => j !== i && S.panes[j].cur?.id === id); if (twin !== undefined) return activate(twin);
  const p = S.panes[i]; Object.assign(p, newPane(), { cur: c }); if (i === S.act) S.doc = null;
  drawHead(i); drawList(); drawSay(i); keep();
  const root = paneEl(i); if (root) { $('.talk', root).innerHTML = ''; const d = localStorage.getItem('d:' + id); if (d && !$('.box', root).value) $('.box', root).value = d; }
  if (root) $('.talk', root).innerHTML = `<div class="empty">${c.host ? esc(t('正在向 {name} 讀取', { name: nm(c.machine) })) : t('讀取中')}</div>`;
  try {
    const r = await invoke('conversation', { tool: c.tool, path: c.path, offset: null, host: c.host || null });
    if (!p.cur || p.cur.id !== id) return;
    p.msgs = r.msgs; p.offset = r.offset; p.cut = r.cut; drawTalk(i, false); if (i === S.act) drawPanel();
    p.run = await invoke('status', { id }); drawSay(i);
  } catch (e) { if (root && p.cur?.id === id) $('.talk', root).innerHTML = `<div class="empty">${t('讀不到這個對話：')}${esc(e)}</div>`; }
}
// The window comes back the way it was left: the same conversations in the same panes.
const keep = () => localStorage.setItem('open', JSON.stringify(S.panes.map(p => p.cur?.id || null)));
async function restore() {
  let ids = []; try { ids = JSON.parse(saved('open', '[]')); } catch { /* an old value: start empty */ }
  for (const i of shownPanes()) if (ids[i] && !S.panes[i].cur && !S.panes[i].draft && S.convs.some(c => c.id === ids[i])) await openConv(ids[i], i);
}
// A reply came while the window was not in front: the taskbar button lights up and the title says so.
function arrived(c, st) {
  if (!away()) return;
  document.title = `${st.error ? t('✕ 沒完成') : t('● 有回覆')}：${c.title.slice(0, 20)} — ${t('AI 工作台')}`;
  try { window.__TAURI__.window.getCurrentWindow().requestUserAttention(2); } catch { /* the title still says it */ }
}
function activate(i) {
  if (S.act === i) return; S.act = i; S.doc = null;
  $$('.pane').forEach(x => x.classList.toggle('act', Number(x.dataset.i) === i)); drawList(); drawPanel();
}
let tick = 0; const pollingNow = new Set();
async function follow() {
  tick++;
  for (const i of shownPanes()) {
    const p = S.panes[i]; const c = p.cur; if (!c || p.offset == null || pollingNow.has(i)) continue;
    if (c.host && tick % 4) continue; // another computer is asked over ssh: every five seconds is enough
    pollingNow.add(i);
    try {
      const r = await invoke('conversation', { tool: c.tool, path: c.path, offset: p.offset, host: c.host || null });
      if (p.cur && p.cur.id === c.id && (r.offset !== p.offset || r.reset)) { p.offset = r.offset; if (r.reset) { p.msgs = r.msgs; p.cut = r.cut; } else p.msgs.push(...r.msgs); if (r.msgs.length || r.reset) { drawTalk(i, !r.reset); if (i === S.act) drawPanel(); } }
      if (p.run.running) { const st = await invoke('status', { id: c.id }); if (p.cur && p.cur.id === c.id) { const same = st.running === p.run.running && st.queued === p.run.queued; p.run = st; if (!same) { drawSay(i); if (!st.running) { arrived(c, st); loadList(); } } } }
    } catch { /* the file is busy this second; the next round reads it */ }
    pollingNow.delete(i);
  }
}

// ---------------------------------------------------------------- speaking
// 'send' = this workbench continues the conversation; 'vscode' = the words are put into the VS Code panel that has it open.
function mode(p) {
  const c = p.cur;
  const reply = t('在這裡回話。Enter 送出，Shift+Enter 換行');
  if (p.draft) return { how: 'send', hint: t('寫第一句話。Enter 送出，Shift+Enter 換行') };
  if (p.want) return { how: null, hint: c ? t('正在接手') : t('新對話正在開始'), note: c ? t('正在這裡另開一份接續的對話，幾秒後自動切過去。') : '' };
  if (!c) return { how: null, hint: t('選一個對話後在這裡回話') };
  if (p.run.running) return { how: 'send', label: t('排隊'), hint: t('它還在處理。現在寫的話會排隊，輪到就自動送出'), note: p.run.queued ? t('它正在處理。已排 {n} 句，輪到就送出；按「中斷」會連排隊的一起取消。', { n: p.run.queued }) : t('已送出，它正在處理。回應會出現在上面；想到什麼可以先寫，會排隊。') };
  const far = c.host ? S.machines.find(m => m.host === c.host) : null;
  if (far && !far.helper) return { how: null, hint: t('{name} 的常駐程式沒在跑', { name: nm(c.machine) }), note: t('{name} 上負責回話的常駐程式沒有在跑，現在只能看。', { name: nm(c.machine) }) };
  const at = via => (c.host ? t('{name} 的 {via}', { name: nm(c.machine), via: t(via) }) : t(via));
  const carry = (where) => ({ how: 'carry', label: t('帶著內容接手'), hint: reply, note: t('這個對話開在 {where}，別的程式不能直接接它的話。在這裡回，會開一個新的 {tool} 對話，帶著它最近的內容接下去做；原對話不會被動到。帶過去的是最近的對話內容，不是完整歷史。', { where: at(where), tool: TOOL[c.tool] }) });
  if (!c.cwd) return { how: null, hint: t('這個對話沒有記錄資料夾'), note: t('這個對話沒有記錄它在哪個資料夾，沒辦法在這裡接手，只能看。') };
  if (c.tool === 'agy' && c.via !== '工作台') return carry('Antigravity 桌面版');
  if (c.tool === 'codex' && c.via !== '工作台' && Date.now() - c.updated_ms < 3600e3) return carry(c.via);
  if (c.tool === 'claude' && c.state !== 'closed') return { how: 'fork', label: t('在這裡接手'), hint: reply, note: t('這個對話開在 {where}。在這裡回，會另開一份接續的對話：到目前為止的內容都帶過來，之後就在工作台進行。{via} 那邊的原對話不會被動到，也不會跳過去。', { where: at(c.via), via: t(c.via) }) };
  return { how: 'send', hint: reply, note: p.run.error ? `${t('上一句沒有完成：')}${p.run.error}` : '', bad: Boolean(p.run.error) };
}
function drawSay(i) {
  const p = S.panes[i]; const root = paneEl(i); if (!root) return; const m = mode(p);
  const box = $('.box', root), send = $('.send', root), note = $('.note', root);
  box.disabled = !m.how; send.disabled = !m.how; box.placeholder = m.hint; send.textContent = m.label || t('送出');
  note.textContent = p.told || m.note || ''; note.className = `note${m.bad && !p.told ? ' bad' : ''}`;
  $('.halt', root).hidden = !p.run.running;
}
function tell(i, text, bad) { const root = paneEl(i); if (!root) return; const n = $('.note', root); n.textContent = text; n.className = `note${bad ? ' bad' : ''}`; }
async function sendNow(i) {
  const p = S.panes[i]; const root = paneEl(i); const box = $('.box', root); const text = box.value.trim(); const m = mode(p);
  if (!text || !m.how) return;
  try {
    if (p.draft) {
      const cwd = $('.wherepath', root)?.value.trim() || $('.where', root)?.value || p.draft.cwd; if (!cwd) throw new Error(t('先選一個專案，或填資料夾'));
      box.disabled = true; $('.send', root).disabled = true; // one press, one conversation
      const id = await invoke('begin', { tool: p.draft.tool, cwd, text, host: p.draft.host || null, account: p.draft.host ? null : (p.draft.account || null) });
      box.value = ''; p.draft = null; p.want = id; drawHead(i); drawSay(i);
      return;
    }
    const c = p.cur;
    if (m.how === 'fork') {
      box.disabled = true; $('.send', root).disabled = true;
      p.want = await invoke('take_over', { id: c.id, cwd: c.cwd, text, account: c.account || null, host: c.host || null });
      box.value = ''; drawSay(i);
      return;
    }
    if (m.how === 'carry') {
      box.disabled = true; $('.send', root).disabled = true;
      p.want = await invoke('begin', { tool: c.tool, cwd: c.cwd, text: digest(c, p.msgs, text), host: c.host || null, account: c.host ? null : (c.account || null) });
      box.value = ''; drawSay(i);
      return;
    }
    await invoke('say', { tool: c.tool, id: c.id, cwd: c.cwd, text, host: c.host || null, account: c.account || null });
    box.value = ''; localStorage.removeItem('d:' + c.id); p.run = await invoke('status', { id: c.id }); drawSay(i); loadList(); box.focus();
  } catch (e) { drawSay(i); tell(i, String(e.message || e), true); }
}
// The recent words of a conversation that cannot be continued in place, short enough to be a first message.
function digest(c, msgs, text) {
  const said = msgs.filter(m => m.kind === 'text' && m.text.trim()); const out = []; let room = 16000;
  for (let k = said.length - 1; k >= 0 && out.length < 30 && room > 0; k--) {
    const t = said[k].text.trim(); const part = t.length > 1800 ? `${t.slice(0, 900)}\n${window.t('…（中間略）…')}\n${t.slice(-800)}` : t;
    room -= part.length; out.unshift(`【${said[k].role === 'user' ? window.t('使用者') : window.t('助理')}】${part}`);
  }
  const files = made(msgs).files.map(([f]) => f).slice(0, 20);
  return `${t('這是接續另一個對話的工作（原對話「{title}」，開在別的程式裡，不能直接接話）。下面是它最近的內容，照時間順序。請先讀完，需要時自己查看資料夾裡的檔案確認現況，再處理最後的新要求。', { title: c.title })}\n\n${out.join('\n\n')}${files.length ? `\n\n${t('原對話動過的檔案：')}\n${files.join('\n')}` : ''}\n\n【${t('使用者的新要求')}】${text}`;
}
function newConv(cwd) {
  const first = S.convs.find(c => !c.host && c.cwd); const from = P().cur;
  const p = P(); Object.assign(p, newPane(), { draft: { cwd: cwd || from?.cwd || first?.cwd || '', tool: 'claude', host: cwd ? '' : (from?.host || '') } }); S.doc = null;
  drawHead(S.act); drawList(); drawSay(S.act);
  $('#panel').innerHTML = `<div class="empty">${t('新對話開始後，它做出來的東西會顯示在這裡。')}</div>`; $('.box', paneEl(S.act)).focus();
}

// ---------------------------------------------------------------- right: what the active conversation made and touched
const WRITES = new Set(['Edit', 'Write', 'NotebookEdit', 'MultiEdit', 'write_to_file', 'write_file', 'edit_file', 'replace_file_content']);
const RUNS = new Set(['Bash', 'PowerShell', 'shell', 'shell_command', 'exec_command', 'run_command']);
const SHOWN = /\.(html?|md|markdown|pdf|png|jpe?g|gif|webp|svg|txt|csv|json)$/i;
const PATHS = /(?:[A-Za-z]:[\\/]|\/(?:Users|home|tmp)\/)[^\s`"'<>|*?，。、；：）)\]]+\.(?:html?|md|pdf|png|jpe?g|gif|webp|svg|csv|txt|json)/gi;
const LINKS = /https?:\/\/[^\s`"'<>）)\]，。、]+/gi;
// Files it wrote, and files and addresses it named in its answers. Newest first, each once.
function made(msgs) {
  const files = new Map(); const links = new Map();
  for (const m of msgs) {
    if (m.kind === 'tool' && WRITES.has(m.tool) && SHOWN.test(m.text)) files.set(m.text, { how: '寫的', at: m.at });
    if (m.kind === 'text' && m.role === 'assistant') {
      for (const p of m.text.match(PATHS) || []) if (!files.has(p)) files.set(p, { how: '提到的', at: m.at });
      for (const u of m.text.match(LINKS) || []) links.set(u.replace(/[.,;:]+$/, ''), m.at);
    }
  }
  return { files: [...files].reverse(), links: [...links].reverse() };
}
// WebView2 reaches a program's own scheme as http://<scheme>.localhost, the others as <scheme>://localhost
const previewUrl = p => (/Windows/.test(navigator.userAgent) ? 'http://preview.localhost/' : 'preview://localhost/') + String(p).replace(/\\/g, '/').split('/').map(encodeURIComponent).join('/');
async function showDoc(path) {
  S.doc = { path, state: 'loading' }; drawPanel(); const host = P().cur?.host;
  try { const local = host ? await invoke('far_doc', { host, path }) : path; const d = await invoke('doc', { path: local }); d.local = local; if (S.doc && S.doc.path === path) { S.doc = { path, ...d, state: 'ok' }; drawPanel(); } }
  catch (e) { if (S.doc && S.doc.path === path) { S.doc = { path, state: 'bad', error: String(e) }; drawPanel(); } }
}
function viewHtml(d) {
  if (d.state === 'loading') return `<div class="empty">${t('讀取中')}</div>`;
  if (d.state === 'bad') return `<div class="empty">${esc(d.error)}</div>`;
  if (d.kind === 'image') return `<img src="${esc(previewUrl(d.local || d.path))}" alt="${esc(base(d.path))}">`;
  // a page may run its own scripts, in a box of its own: it cannot reach the workbench or the network
  if (d.kind === 'page') return /\.pdf$/i.test(d.path) ? `<iframe src="${esc(previewUrl(d.local || d.path))}" title="${esc(base(d.path))}"></iframe>` : `<iframe sandbox="allow-scripts" src="${esc(previewUrl(d.local || d.path))}" title="${esc(base(d.path))}"></iframe>`;
  return /\.(md|markdown)$/i.test(d.path) ? `<div class="body">${md(d.text)}</div>` : `<pre class="raw">${esc(d.text)}</pre>`;
}
function drawPanel() {
  const el = $('#panel'); const p = P(); const c = p.cur;
  if (!c) { if (!p.draft) el.innerHTML = `<div class="empty">${t('選一個對話後，這裡顯示它做出來的網頁、文件和圖片，還有它改的檔案與跑的指令。')}</div>`; return; }
  const tools = p.msgs.filter(m => m.kind === 'tool');
  if (S.tab === 'docs') {
    const { files, links } = made(p.msgs);
    if (!files.length && !links.length) { el.innerHTML = `<div class="empty">${t('載入的這一段裡，它沒有寫或提到網頁、文件、圖片。')}</div>`; return; }
    const far = c.host ? `<div class="empty" style="padding:8px 0">${esc(t('檔案在 {name} 上，點了會拿一份過來看（12 MB 以內；網頁裡引用的其他檔案不會跟來）。', { name: nm(c.machine) }))}</div>` : '';
    const rows = files.map(([f, x]) => `<button class="docrow${S.doc && S.doc.path === f ? ' on' : ''}" data-doc="${esc(f)}"><b>${esc(base(f))}</b><span>${t(x.how)}${x.at ? ` · ${clock(x.at)}` : ''}</span></button>`).join('')
      + links.slice(0, 30).map(([u, at]) => `<button class="docrow" data-link="${esc(u)}"><b>↗ ${esc(u.replace(/^https?:\/\//, '').slice(0, 60))}</b><span>${t('用瀏覽器開')}${at ? ` · ${clock(at)}` : ''}</span></button>`).join('');
    const d = S.doc;
    el.innerHTML = `${far}<div class="doclist">${rows}</div>` + (d ? `<div class="viewbar"><b title="${esc(d.path)}">${esc(base(d.path))}</b><span class="grow"></span><button class="mini" data-out="${esc(d.local || d.path)}">${t('用外面的程式開')}</button></div><div class="view">${viewHtml(d)}</div>` : (c.host ? '' : `<div class="empty">${t('點上面任一個檔案，在這裡直接看。網址會用瀏覽器開。')}</div>`));
  } else if (S.tab === 'files') {
    const files = new Map();
    for (const m of tools) if (WRITES.has(m.tool)) files.set(m.text, { n: (files.get(m.text)?.n || 0) + 1, at: m.at });
    const rows = [...files].reverse();
    el.innerHTML = rows.length ? rows.map(([f, x]) => `<div class="row"><b>${esc(base(f))}</b> <span class="tag">${t('{n} 次', { n: x.n })}</span><small>${esc(f)}${x.at ? ` · ${clock(x.at)}` : ''}</small></div>`).join('') : `<div class="empty">${t('載入的這一段裡沒有改檔案。')}</div>`;
  } else if (S.tab === 'cmds') {
    const rows = tools.filter(m => RUNS.has(m.tool)).slice(-80).reverse();
    el.innerHTML = rows.length ? rows.map(m => `<div class="row">${esc(m.text)}<small>${m.at ? clock(m.at) : ''}</small></div>`).join('') : `<div class="empty">${t('載入的這一段裡沒有跑指令。')}</div>`;
  } else {
    const said = p.msgs.filter(m => m.kind === 'text');
    el.innerHTML = `<dl><dt>${t('專案')}</dt><dd>${esc(t(c.project))}</dd><dt>${t('資料夾')}</dt><dd>${esc(c.cwd)}</dd><dt>${t('誰處理')}</dt><dd>${TOOL[c.tool]}</dd><dt>${t('電腦')}</dt><dd>${esc(nm(c.machine))}</dd><dt>${t('從哪開的')}</dt><dd>${esc(t(c.via))}</dd><dt>${t('狀態')}</dt><dd>${STATE[c.state]}</dd><dt>${t('最後動作')}</dt><dd>${ago(c.updated_ms)}</dd>
      <dt>${t('你說了')}</dt><dd>${t('{n} 次', { n: said.filter(m => m.role === 'user').length })}</dd><dt>${t('它回了')}</dt><dd>${t('{n} 次', { n: said.filter(m => m.role === 'assistant').length })}</dd><dt>${t('做了')}</dt><dd>${t('{n} 個步驟', { n: tools.length })}</dd></dl>${p.cut ? `<p class="empty" style="padding:14px 0 0">${t('數字只算載入的最後一段。')}</p>` : ''}`;
  }
}

// ---------------------------------------------------------------- wiring: left
$('#list').addEventListener('click', e => {
  const add = e.target.closest('[data-new]'); if (add) return newConv(add.dataset.new);
  const drop = e.target.closest('[data-drop]');
  if (drop) { if (drop.dataset.sure) return invoke('remove_machine', { host: drop.dataset.drop }).then(loadList); drop.dataset.sure = '1'; drop.textContent = t('再按一次，移除 {name}', { name: nm(drop.dataset.name) }); return; }
  const p = e.target.closest('.proj'); if (p) { const n = `${by()}:${p.dataset.p}`; S.shut.has(n) ? S.shut.delete(n) : S.shut.add(n); return drawList(); }
  const b = e.target.closest('.conv'); if (b) openConv(b.dataset.id);
});
$('#new').addEventListener('click', () => newConv());
$('#foot').addEventListener('click', async e => {
  if (e.target.closest('[data-addm]')) { $('#foot').innerHTML = `<div class="addm"><input class="mname" placeholder="${t('名稱，例如 筆電')}" maxlength="20"><input class="mhost" placeholder="${t('ssh 連線名稱，例如 studio')}" maxlength="60"><button class="mini" data-addgo>${t('加入')}</button><button class="mini" data-addno>${t('取消')}</button><div class="msg2">${t('那台要先能用 ssh 金鑰從這台連進去。目前只支援 Apple 晶片的 Mac。')}</div></div>`; return; }
  if (e.target.closest('[data-addno]')) { $('#foot').innerHTML = ''; return drawFoot(); }
  if (e.target.closest('[data-addgo]')) {
    const out = $('#foot .msg2'); out.textContent = t('正在連線並安裝，約十幾秒'); out.className = 'msg2';
    try { out.textContent = await invoke('add_machine', { name: $('#foot .mname').value, host: $('#foot .mhost').value.trim() }); setTimeout(() => { $('#foot').innerHTML = ''; loadList(); }, 2500); }
    catch (err) { out.textContent = String(err); out.className = 'msg2 bad'; }
  }
});
const pick = (box, attr, set) => $(box).addEventListener('click', e => { const b = e.target.closest(`button[data-${attr}]`); if (!b) return; set(b.dataset[attr]); $$(`${box} button[data-${attr}]`).forEach(x => x.classList.toggle('on', x === b)); drawList(); });
pick('#filters', 'f', v => { S.filter = v; });
pick('#tools', 'tool', v => { S.tool = v; });
pick('#group', 'g', v => { S.group = v; localStorage.setItem('group', v); });
$$('#group [data-g]').forEach(x => x.classList.toggle('on', x.dataset.g === S.group));
$('#fold').addEventListener('click', () => { const k = by(); for (const c of S.convs) S.shut.add(`${k}:${c[k]}`); drawList(); });
$('#unfold').addEventListener('click', () => { S.shut.clear(); drawList(); });
$('#q').addEventListener('input', e => { S.q = e.target.value; drawList(); });

// ---------------------------------------------------------------- wiring: middle
$('#midbar').addEventListener('click', e => {
  const b = e.target.closest('[data-lay]'); if (!b) return;
  S.layout = b.dataset.lay; localStorage.setItem('layout', S.layout); buildPanes(); drawList(); drawPanel();
});
const paneOf = e => { const x = e.target.closest('.pane'); return x ? Number(x.dataset.i) : null; };
$('#panes').addEventListener('mousedown', e => { const i = paneOf(e); if (i !== null) activate(i); }, true);
$('#panes').addEventListener('click', async e => {
  const i = paneOf(e); if (i === null) return; const p = S.panes[i];
  if (e.target.closest('.send')) return sendNow(i);
  if (e.target.closest('.halt') && p.cur) { try { await invoke('stop', { id: p.cur.id }); } catch (err) { tell(i, String(err), true); return; } p.run = await invoke('status', { id: p.cur.id }); drawSay(i); return loadList(); }
  const keep = () => { p.draft.cwd = $('.where', paneEl(i))?.value || p.draft.cwd; };
  const ab = e.target.closest('[data-acct]'); if (ab && p.draft) { keep(); p.draft.account = ab.dataset.acct; return drawHead(i); }
  if (e.target.closest('[data-addacct]') && p.draft) {
    const name = $('.acctname', paneEl(i)).value.trim(); keep();
    try { await invoke('add_account', { tool: p.draft.tool, name }); S.accounts = await invoke('accounts'); p.draft.account = name; drawHead(i); tell(i, t('已開一個終端機視窗，請在裡面登入「{name}」這個帳號。登入完就能用它開對話。', { name })); }
    catch (err) { tell(i, String(err), true); }
    return;
  }
  const hb = e.target.closest('[data-host]'); if (hb && p.draft) { p.draft.host = hb.dataset.host; p.draft.cwd = ''; return drawHead(i); }
  const who = e.target.closest('[data-who]'); if (who && p.draft && !who.disabled) { p.draft.cwd = $('.where', paneEl(i))?.value || p.draft.cwd; p.draft.tool = who.dataset.who; p.draft.account = ''; drawHead(i); }
});
// Enter sends; while a Chinese input method is still choosing characters, Enter belongs to it.
$('#panes').addEventListener('keydown', e => { if (e.target.classList.contains('box') && e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) { e.preventDefault(); sendNow(paneOf(e)); } });

// ---------------------------------------------------------------- wiring: right, and the bars that are dragged
$('#tabs').addEventListener('click', e => { const b = e.target.closest('button[data-t]'); if (!b) return; S.tab = b.dataset.t; $$('#tabs button[data-t]').forEach(x => x.classList.toggle('on', x === b)); drawPanel(); });
$('#panel').addEventListener('click', e => {
  const d = e.target.closest('[data-doc]'); if (d) return showDoc(d.dataset.doc);
  const o = e.target.closest('[data-link],[data-out]'); if (o) invoke('open_outside', { target: o.dataset.link || o.dataset.out }).catch(err => tell(S.act, String(err), true));
});
function rightShown(on) { document.body.classList.toggle('noright', !on); $('#showright').hidden = on; localStorage.setItem('right', on ? '1' : '0'); }
$('#hideright').addEventListener('click', () => rightShown(false));
$('#showright').addEventListener('click', () => rightShown(true));
const lw = () => $('#left').getBoundingClientRect().width;
const setLw = px => { const w = Math.round(Math.min(Math.max(px, 220), 640)); document.documentElement.style.setProperty('--lw', `${w}px`); return w; };
const setRw = px => { const w = Math.round(Math.min(Math.max(px, 260), innerWidth - lw() - 320)); document.documentElement.style.setProperty('--rw', `${w}px`); return w; };
function drag(start, move, done) {
  start.preventDefault(); document.body.classList.add('drag');
  const stop = () => { document.body.classList.remove('drag', 'v'); removeEventListener('mousemove', move); removeEventListener('mouseup', stop); done?.(); };
  addEventListener('mousemove', move); addEventListener('mouseup', stop);
}
$('#rsplit').addEventListener('mousedown', e => { let w; drag(e, m => { w = setRw(innerWidth - m.clientX); }, () => { if (w) localStorage.setItem('rw', w); }); });
$('#rsplit').addEventListener('dblclick', () => { localStorage.removeItem('rw'); document.documentElement.style.removeProperty('--rw'); });
$('#lsplit').addEventListener('mousedown', e => { let w; drag(e, m => { w = setLw(m.clientX); }, () => { if (w) localStorage.setItem('lw', w); }); });
$('#lsplit').addEventListener('dblclick', () => { localStorage.removeItem('lw'); document.documentElement.style.removeProperty('--lw'); });
// the bars between conversations: each keeps its place as a share of the middle, so it survives a window resize
$('#panes').addEventListener('mousedown', e => {
  const v = e.target.classList.contains('vsplit'); if (!v && !e.target.classList.contains('hsplit')) return;
  const el = $('#panes'); const box = el.getBoundingClientRect(); if (!v) document.body.classList.add('v'); let pc;
  drag(e, m => { const f = v ? (m.clientX - box.left) / box.width : (m.clientY - box.top) / box.height; pc = Math.round(Math.min(Math.max(f, 0.15), 0.85) * 1000) / 10; el.style.setProperty(v ? '--fx' : '--fy', `${pc}%`); }, () => { if (pc) localStorage.setItem(v ? 'fx' : 'fy', pc); });
});
$('#panes').addEventListener('dblclick', e => { const v = e.target.classList.contains('vsplit'); if (!v && !e.target.classList.contains('hsplit')) return; localStorage.removeItem(v ? 'fx' : 'fy'); $('#panes').style.setProperty(v ? '--fx' : '--fy', '50%'); });

// ---------------------------------------------------------------- dragging: a conversation into a pane, a pane onto another
let carried = null; // { conv: id } or { pane: i }
$('#list').addEventListener('dragstart', e => { const b = e.target.closest('.conv'); if (!b) return; carried = { conv: b.dataset.id }; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', b.dataset.id); });
$('#panes').addEventListener('dragstart', e => { const h = e.target.closest('.head'); const i = paneOf(e); if (!h || i === null) return e.preventDefault(); carried = { pane: i }; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', `pane ${i}`); });
const lit = on => $$('.pane.drop').forEach(x => { if (x !== on) x.classList.remove('drop'); });
$('#panes').addEventListener('dragover', e => { const x = e.target.closest('.pane'); if (!carried || !x || carried.pane === Number(x.dataset.i)) return lit(null); e.preventDefault(); x.classList.add('drop'); lit(x); });
$('#panes').addEventListener('dragleave', e => { if (!e.relatedTarget || !$('#panes').contains(e.relatedTarget)) lit(null); });
addEventListener('dragend', () => { carried = null; lit(null); });
$('#panes').addEventListener('drop', e => {
  const i = paneOf(e); const c = carried; carried = null; lit(null); if (i === null || !c) return; e.preventDefault();
  if (c.conv) { activate(i); return openConv(c.conv, i); }
  if (c.pane !== undefined && c.pane !== i) { [S.panes[c.pane], S.panes[i]] = [S.panes[i], S.panes[c.pane]]; S.act = i; S.doc = null; buildPanes(); drawList(); drawPanel(); }
});

// ---------------------------------------------------------------- start
// The sentences written in index.html, and the choice of language. Changing it starts the window again in that language.
for (const el of $$('body *')) {
  for (const a of ['placeholder', 'title', 'aria-label']) if (el.hasAttribute(a)) el.setAttribute(a, t(el.getAttribute(a)));
  for (const n of el.childNodes) { const s = n.nodeType === 3 ? n.nodeValue.trim() : ''; if (s) n.nodeValue = n.nodeValue.replace(s, t(s)); }
}
document.documentElement.lang = LANG === 'zh-TW' ? 'zh-Hant' : LANG; document.title = t('AI 工作台');
$('#lang').innerHTML = Object.entries(LANGS).map(([k, v]) => `<option value="${k}"${k === LANG ? ' selected' : ''}>${v}</option>`).join('');
$('#lang').addEventListener('change', e => { localStorage.setItem('lang', e.target.value); location.reload(); });
if (saved('lw', '')) setLw(Number(saved('lw', '330')));
if (saved('rw', '')) setRw(Number(saved('rw', '420')));
rightShown(saved('right', '1') !== '0');
buildPanes();
invoke('machine').then(m => { S.here = m; });
loadList().then(restore);
// Nobody is looking: ask six times less often. A reply that is being waited for is still noticed within seconds.
const away = () => document.hidden || !document.hasFocus(); let slowL = 0, slowF = 0;
setInterval(() => { if (!away() || ++slowL % 6 === 0) loadList(); }, 5000);
setInterval(() => { if (!away() || ++slowF % 4 === 0) follow(); }, 1200);
addEventListener('focus', () => { document.title = t('AI 工作台'); loadList(); });
$('#panes').addEventListener('input', e => { const i = paneOf(e); const id = i === null ? null : S.panes[i].cur?.id; if (!id || !e.target.classList.contains('box')) return; e.target.value ? localStorage.setItem('d:' + id, e.target.value) : localStorage.removeItem('d:' + id); });
