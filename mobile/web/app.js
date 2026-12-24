import { KEYS, bytes, chunks, control, failure, keyBytes, links, newer, pasted, rows, waitingFirst, whole } from "./logic.js";

const $ = id => document.getElementById(id);
const sleep = ms => new Promise(done => setTimeout(done, ms));

// The bridge: each question has a number and its answer comes back with it.
const asked = new Map();
let number = 0;
function ask(method, ...args) {
  return new Promise(done => { asked.set(++number, done); Phone[method](number, ...args); });
}
async function call(computer, op, params = {}) {
  const answer = await ask("call", computer, op, JSON.stringify(params));
  if (answer.err) throw Object.assign(new Error(answer.err.code), { code: answer.err.code, text: answer.err.text });
  return answer.ok;
}

let computers = JSON.parse(Phone.computers());
const save = () => Phone.saveComputers(JSON.stringify(computers));
const seen = new Map(); // computer id → { rows, error }
let open = false, screen = "locked", current = null;

function show(name) {
  screen = name;
  for (const s of document.querySelectorAll("section")) s.hidden = s.id !== name;
  if (name !== "link") stopCamera();
  $("link").querySelector(".back").hidden = !computers.length;
  if (name === "list") { draw(); refresh(); }
}

// List
function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"), use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#${name}`); svg.setAttribute("aria-hidden", "true"); svg.append(use);
  return svg;
}
function el(tag, className, text) {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}
let drawn = "";
function draw() {
  const now = JSON.stringify([computers, [...seen]]);
  if (now === drawn) return;
  drawn = now;
  $("computers").replaceChildren(...computers.map(c => {
    const box = el("div", "computer"), head = el("div", "computer-head"), remove = el("button", "icon"), state = seen.get(c.id);
    const add = el("button", "launch primary");
    add.setAttribute("aria-label", `Launch en ${c.name}`);
    add.append(icon("plus"), "Launch");
    add.onclick = () => choose(c);
    add.disabled = !state?.rows;
    remove.setAttribute("aria-label", `Quitar ${c.name}`);
    remove.append(icon("trash"));
    remove.onclick = () => forget(c);
    head.append(el("h2", "", c.name), remove, add);
    box.append(head);
    if (!state) box.append(el("p", "muted", "Conectando…"));
    else if (state.error) {
      box.append(el("p", "error", failure(state.error)));
      if (c.at) box.append(el("p", "muted", `Última conexión: ${new Date(c.at).toLocaleString("es-AR", { dateStyle: "short", timeStyle: "short" })}`));
    } else if (!state.rows.length) box.append(el("p", "muted", "No hay terminales abiertas."));
    else for (const r of waitingFirst(state.rows)) {
      const row = el("button", `row ${r.kind}`), copy = el("div");
      copy.append(el("b", "", r.name), el("span", "", r.folder));
      if (r.text) copy.append(el("span", "signal", r.text));
      row.append(icon(r.kind || "prompt"), copy);
      row.onclick = () => enter(c, r);
      box.append(row);
    }
    return box;
  }));
}
const busy = new Set();
function refresh() {
  if (!open || screen !== "list" && !current) return;
  for (const c of current ? [current.computer] : computers) {
    if (busy.has(c.id)) continue;
    busy.add(c.id);
    Promise.all([call(c.id, "term_list"), call(c.id, "native_activity", { sample: false }).catch(() => null)])
      .then(([list, activity]) => {
        const first = !seen.get(c.id)?.rows;
        seen.set(c.id, { rows: rows(list, activity?.sessions) });
        if (first) { c.at = Date.now(); save(); offer(c); }
        watch(c);
      }, e => { if (e.code !== "locked" && !current) seen.set(c.id, { error: e.code === "outcome_unknown" ? "unreachable" : e.code }); })
      .finally(() => { busy.delete(c.id); if (screen === "list") draw(); else drawTabs(); });
  }
}
setInterval(refresh, 3000);

async function sure(question, detail, verb, danger = true) {
  $("question").textContent = question;
  $("detail").textContent = detail;
  $("yes").textContent = verb;
  $("yes").className = danger ? "danger" : "primary";
  $("confirm").returnValue = "no";
  $("confirm").showModal();
  await new Promise(done => { $("confirm").onclose = done; });
  return $("confirm").returnValue === "yes";
}
async function forget(c) {
  if (!await sure(`¿Quitar ${c.name}?`, "Para usarla otra vez hay que vincularla con otro código.", "Quitar")) return;
  computers = computers.filter(other => other !== c);
  seen.delete(c.id);
  save();
  show(computers.length ? "list" : "link");
}

// Open: a new terminal or one of the launches saved in the computer.
let choosing = null;
async function choose(c) {
  const mine = choosing = {};
  $("open-title").textContent = `Abrir en ${c.name}`;
  $("open-text").textContent = "";
  $("open-text").className = "";
  const plain = option("Terminal nueva", "", false, () => call(c.id, "term_create", { size: { rows: 24, cols: 80 } }).then(t => ({ id: t.terminal_id, name: "Terminal" })));
  $("open-list").replaceChildren(plain);
  $("open").showModal();
  function option(name, kind, full, run) {
    const row = el("button", "row"), copy = el("div");
    copy.append(el("b", "", name));
    if (kind) copy.append(el("span", "", kind));
    if (full) copy.append(el("span", "full", "Acceso total"));
    row.append(icon("prompt"), copy);
    row.onclick = async () => {
      for (const b of $("open-list").children) b.disabled = true;
      $("open-text").className = "";
      $("open-text").textContent = "Abriendo…";
      try {
        const made = await run();
        if (choosing !== mine) return;
        $("open").close();
        if (open && (screen === "list" || current)) go(c, { ...made, fresh: true });
      } catch (e) {
        if (choosing !== mine) return;
        $("open-text").className = "error";
        $("open-text").textContent = e.code === "outcome_unknown" ? "La PC no confirmó. Fijate en la lista si se abrió antes de repetir." : e.text || failure(e.code);
        for (const b of $("open-list").children) b.disabled = false;
      }
    };
    return row;
  }
  try {
    const saved = await call(c.id, "launches");
    if (choosing === mine) $("open-list").append(...saved.map(l => option(l.name, l.kind, l.full_access,
      () => call(c.id, "launch", { id: l.id }).then(t => ({ id: t.terminal_id, name: t.title || l.name })))));
  } catch (e) {
    if (choosing === mine && !$("open-text").textContent) $("open-text").textContent = `No se pudieron leer los lanzamientos. ${failure(e.code)}`;
  }
}
$("open").onclose = () => { choosing = null; refresh(); };
$("open-cancel").onclick = () => $("open").close();

// News: the computer learns the key that only hears them.
let watcher = Phone.watcher();
function paintNotices() {
  $("notices").setAttribute("aria-pressed", !!watcher);
  $("notices").querySelector("use").setAttribute("href", watcher ? "#bell" : "#bell-off");
}
function watch(c) {
  if ((c.watcher ?? "") === watcher) return;
  const now = watcher;
  call(c.id, "watcher", { id: now || null }).then(() => { c.watcher = now; save(); }, () => {});
}
$("notices").onclick = async () => {
  if (watcher) { if (await sure("¿Apagar los avisos?", "El celular deja de avisarte cuando un agente termina o te espera.", "Apagar", false)) Phone.notices(false); }
  else if (await sure("¿Activar los avisos?", "Te avisa cuando un agente termina o te espera, también con la app cerrada. Deja una conexión abierta y gasta algo de batería.", "Activar", false)) Phone.notices(true);
};
let quiet;
function tellList(text) {
  $("list-text").textContent = text;
  $("list-text").hidden = false;
  clearTimeout(quiet);
  quiet = setTimeout(() => { $("list-text").hidden = true; }, 6000);
}
paintNotices();

// Update: the app comes from a computer that has a newer one.
const OFFER = "Hay una versión nueva de la app.";
let update = null, updating = false;
function tellUpdate(text, wrong) {
  $("update-text").textContent = text;
  $("update-text").classList.toggle("error", !!wrong);
}
async function offer(c) {
  // An older computer answers that it does not know the question.
  const app = await call(c.id, "app").catch(() => null);
  if (updating || !newer(app, update?.code ?? Phone.version())) return;
  update = { ...app, id: c.id };
  tellUpdate(OFFER);
  $("update").hidden = false;
}
$("update").querySelector("button").onclick = async event => {
  const button = event.currentTarget;
  updating = button.disabled = true;
  tellUpdate("Descargando…");
  const answer = await ask("update", update.id, update.size);
  updating = button.disabled = false;
  if (answer.err) tellUpdate(failure(answer.err.code), answer.err.code !== "no_permission");
  else tellUpdate(OFFER); // Android asks from here on, and the owner may say no.
};

// Link
let stream = null, linking = false;
function stopCamera() {
  stream?.getTracks().forEach(t => t.stop());
  stream = null;
  $("video").classList.remove("on");
}
function say(text, wrong) {
  $("link-text").textContent = text;
  $("link-text").classList.toggle("error", !!wrong);
}
$("scan").onclick = async () => {
  say("");
  try { stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment", width: { ideal: 1280 } } }); }
  catch { return say("No se pudo usar la cámara. Pegá el código o permitila en los ajustes de Android.", true); }
  const mine = stream, video = $("video"), canvas = document.createElement("canvas"), pen = canvas.getContext("2d", { willReadFrequently: true });
  if (screen !== "link") return stopCamera();
  video.srcObject = stream;
  video.classList.add("on");
  await video.play().catch(() => {});
  while (stream === mine) {
    const scale = Math.min(1, 720 / Math.max(video.videoWidth, video.videoHeight, 1));
    canvas.width = video.videoWidth * scale; canvas.height = video.videoHeight * scale;
    if (canvas.width) {
      pen.drawImage(video, 0, 0, canvas.width, canvas.height);
      const found = jsQR(pen.getImageData(0, 0, canvas.width, canvas.height).data, canvas.width, canvas.height, { inversionAttempts: "dontInvert" });
      if (found?.data.startsWith("WYSS1")) { stopCamera(); return link(found.data); }
    }
    await sleep(120);
  }
};
$("paste").onsubmit = event => { event.preventDefault(); stopCamera(); link($("code").value.trim()); };
async function link(code) {
  if (linking) return;
  linking = true;
  say(`Aceptá el celular en la PC solo si ahí dice ${Phone.check()}.`);
  const answer = await ask("pair", code);
  linking = false;
  $("code").value = "";
  if (answer.err) return say(failure(answer.err.code), true);
  const { id, name } = answer.ok;
  computers = [...computers.filter(c => c.id !== id), { id, name }];
  seen.delete(id);
  save();
  say("");
  if (screen === "link") show("list");
}
$("add").onclick = () => { say(""); show("link"); };

// Terminal
function status(text, wrong) {
  $("state").textContent = text;
  $("state").classList.toggle("quiet", text === "Conectado");
  $("state").classList.toggle("error", !!wrong);
  const live = !!current?.live;
  for (const e of document.querySelectorAll("#keys button:not(#take), #write button, #text")) e.disabled = !live;
}
// The terminal colors of src/bin/wyss-console-native/palette.rs, in ANSI order.
const NAMES = ["Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White"];
const ANSI = [...NAMES.map(n => n.toLowerCase()), ...NAMES.map(n => `bright${n}`)];
const DARK = "1d1f21 cc6666 b5bd68 f0c674 81a2be b294bb 8abeb7 c5c8c6 666666 d54e53 b9ca4a e7c547 7aa6da c397d8 70c0b1 eaeaea";
const LIGHT = "111827 a40000 075a2c 644200 004f9e 6b2292 00636b 475569 343f50 7f0000 004820 503400 003d7a 571578 004b52 1f2937";
function theme() {
  const dark = matchMedia("(prefers-color-scheme: dark)").matches;
  return {
    overviewRulerBorder: "#00000000",
    ...Object.fromEntries((dark ? DARK : LIGHT).split(" ").map((c, i) => [ANSI[i], `#${c}`])),
    ...(dark ? { background: "#0e0e0e", foreground: "#ececec", cursor: "#e8e3d8" } : { background: "#ffffff", foreground: "#111111", cursor: "#4a4337" }),
  };
}
// Tabs: the terminals of the computer in use.
const drafts = new Map(), known = new Map(); // terminal id → what was being written; its links
let tabbed = "";
function tabs() {
  const all = seen.get(current.computer.id)?.rows ?? [];
  return all.some(r => r.id === current.row.id) ? all : [...all, current.row];
}
function drawTabs() {
  if (!current) return;
  const now = JSON.stringify([current.row.id, tabs()]);
  if (now === tabbed) return;
  const moved = !tabbed.startsWith(JSON.stringify([current.row.id]).slice(0, -1));
  tabbed = now;
  const at = $("tabs").scrollLeft;
  $("tabs").replaceChildren(...tabs().map(r => {
    const mine = r.id === current.row.id, tab = el("div", `tab ${r.kind ?? ""}`), pick = el("button");
    pick.append(icon(r.kind || "prompt"), el("span", "", r.name));
    pick.setAttribute("aria-label", r.text ? `${r.name}, ${r.text}` : r.name);
    tab.append(pick);
    if (mine) {
      const end = el("button", "icon");
      pick.setAttribute("aria-current", "true");
      end.setAttribute("aria-label", `Cerrar ${r.name}`);
      end.append(icon("close"));
      end.onclick = close;
      tab.append(end);
    } else pick.onclick = () => go(current.computer, r);
    return tab;
  }));
  $("tabs").scrollLeft = at;
  if (moved) $("tabs").querySelector("[aria-current]").parentNode.scrollIntoView({ inline: "center", block: "nearest" });
}
$("launch").onclick = () => { if (current) choose(current.computer); };

let ctrl = false;
function setCtrl(on) { ctrl = on; $("ctrl").setAttribute("aria-pressed", on); }

function enter(computer, row) {
  const term = new Terminal({ fontSize: Number(localStorage.fontSize) || 13, fontFamily: "monospace", scrollback: 1000, disableStdin: true, theme: theme(), linkHandler: { activate() {} }, cursorBlink: false, overviewRuler: { width: 6 } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  current = { computer, row, term, fit, live: false, over: false, size: null, widths: new Set(), sending: Promise.resolve() };
  if (row.fresh) answerFor(current);
  closeCopy();
  $("text").value = drafts.get(row.id) ?? "";
  $("screen").replaceChildren();
  show("terminal");
  drawTabs();
  refresh();
  setCtrl(false);
  // ponytail: xterm's own keyboard and its answers to queries are not used; the computer already answers them.
  term.open($("screen"));
  status("Conectando…");
  follow(current);
}
/** A program asks its terminal what it can do as it starts. Until the window of the computer takes a
 * new terminal in, nobody but this screen can answer. */
function answerFor(t) {
  const until = Date.now() + 3000;
  t.term.options.disableStdin = false;
  t.term.attachCustomKeyEventHandler(() => false);
  const answers = t.term.onData(data => {
    if (Date.now() < until && data.startsWith("\x1b")) call(t.computer.id, "term_write", { terminal_id: t.row.id, data: chunks(data)[0] }).catch(() => {});
  });
  setTimeout(() => { answers.dispose(); if (current === t) t.term.options.disableStdin = true; }, 3000);
}
/** Asks for the size of this screen; the computer keeps the one it had to put it back. */
async function claim(t) {
  const size = t.fit.proposeDimensions();
  if (!size?.cols || !size.rows) return;
  t.own = { rows: Math.max(size.rows, 4), cols: Math.max(size.cols, 20) };
  if (t.size && t.size.rows === t.own.rows && t.size.cols === t.own.cols) return;
  await call(t.computer.id, "term_resize", { terminal_id: t.row.id, size: t.own });
}
function adopt(t, size) {
  if (!size) return;
  t.size = size;
  t.widths.add(size.cols);
  if (t.term.rows !== size.rows || t.term.cols !== size.cols) t.term.resize(size.cols, size.rows);
}
const write = (t, data) => new Promise(done => t.term.write(data, done));

async function follow(t) {
  const terminal_id = t.row.id;
  let from = null;
  while (current === t) {
    if (!open) { await sleep(200); continue; }
    try {
      if (from === null) {
        // Before taking the size of this screen: the computer cuts what no longer fits, and xterm wraps it.
        const s = await call(t.computer.id, "term_screen", { terminal_id, scrollback_lines: 500 });
        if (current !== t) return;
        t.term.reset();
        if (s.available) { adopt(t, s.size); await write(t, bytes(s.repaint)); from = s.at; }
        else from = 0;
        await claim(t);
        if (current !== t) return;
        t.live = true;
        if (t.unsure) status("La PC no confirmó el último envío. Mirá la terminal antes de repetirlo.", true);
        else status("Conectado");
      }
      const r = await call(t.computer.id, "term_read", { terminal_id, from, wait_ms: 2000 });
      if (current !== t) return;
      if (r.truncated && from !== 0) { from = null; continue; }
      adopt(t, r.status?.size);
      if (r.data) await write(t, bytes(r.data));
      from = r.next;
      if (r.eof || r.closed) { t.live = false; t.over = true; status("La terminal se cerró."); return; }
    } catch (e) {
      if (current !== t) return;
      t.live = false;
      from = null;
      if (e.code === "not_linked") return status(failure(e.code), true);
      if (/unknown_terminal|not_found/.test(e.code)) { t.over = true; return status("La terminal se cerró."); }
      status("Reconectando…", true);
      await sleep(1500);
    }
  }
}
/** In order and once: after a failure nothing that was waiting is sent. */
function send(t, text) {
  const job = t.sending.then(async () => {
    if (current !== t || !t.live) return false;
    if (t.unsure) { t.unsure = false; status("Conectado"); }
    if (t.size && t.own && (t.size.rows !== t.own.rows || t.size.cols !== t.own.cols)) await claim(t).catch(() => {});
    for (const data of chunks(text)) {
      try { await call(t.computer.id, "term_write", { terminal_id: t.row.id, data }); }
      catch (e) { t.live = false; t.unsure = e.code === "outcome_unknown"; if (current === t) status(failure(e.code), true); return false; }
    }
    return true;
  });
  t.sending = job;
  return job;
}
for (const [name, sequence] of KEYS) {
  const key = el("button", "", name);
  key.type = "button";
  if (sequence === null) { key.id = "ctrl"; key.setAttribute("aria-pressed", "false"); key.onclick = () => { setCtrl(!ctrl); if (ctrl) $("text").focus(); }; }
  else key.onclick = () => { if (current) send(current, keyBytes(sequence, current.term.modes.applicationCursorKeysMode)); };
  // Keeps the keyboard open while keys are pressed.
  key.onpointerdown = event => event.preventDefault();
  $("keys").append(key);
}
// With Ctrl on, the next letter is a key and not text. An Android keyboard composes and its input
// cannot be cancelled: then the field is put back as it was.
let restore = null;
$("text").addEventListener("beforeinput", event => {
  if (!ctrl || !event.data) return;
  const code = control(event.data.at(-1));
  if (event.cancelable) event.preventDefault(); else restore = $("text").value;
  setCtrl(false);
  if (code && current) send(current, code);
});
$("text").addEventListener("input", () => { if (restore !== null) { $("text").value = restore; restore = null; } });
$("write").querySelector("button").onpointerdown = event => event.preventDefault();
$("write").onsubmit = async event => {
  event.preventDefault();
  const t = current, text = $("text").value;
  if (!t?.live) return;
  $("text").value = "";
  // Enter goes apart: together, some programs take it as part of a paste.
  const sent = !text || await send(t, pasted(text, t.term.modes.bracketedPasteMode));
  if (sent) await send(t, "\r");
  else if (!$("text").value) $("text").value = text;
};

// Copy: what the terminal has right now, held still, as text that Android itself selects.
function written(t) {
  const buffer = t.term.buffer.active, lines = [];
  for (let i = 0; i < buffer.length; i++) {
    const line = buffer.getLine(i);
    lines.push({ text: line.translateToString(false), wrapped: line.isWrapped });
  }
  return whole(lines, [...t.widths], known.get(t.row.id));
}
const seenLinks = (t, all) => [...new Set([...links(all), ...known.get(t.row.id) ?? []])];
function openCopy() {
  if (!current || !$("copying").hidden) return;
  const { term } = current, buffer = term.buffer.active, all = written(current), text = some => document.createTextNode(some.map(row => row.text).join("\n"));
  const before = text(all.filter(row => row.at < buffer.viewportY)), now = text(all.filter(row => row.at >= buffer.viewportY));
  now.data = now.data.trimEnd();
  if (before.data) before.data += "\n";
  $("links").replaceChildren(...seenLinks(current, all).map(url => {
    const row = el("button", "row"), text = el("div");
    text.append(el("span", "", url));
    row.setAttribute("aria-label", `Copiar ${url}`);
    row.append(icon("copy"), text);
    row.onclick = () => { Phone.copy(url); taken(row); };
    return row;
  }));
  $("copy-text").style.fontSize = `${term.options.fontSize}px`;
  $("copy-text").replaceChildren(before, now);
  $("text").blur();
  $("copying").hidden = false;
  for (const e of $("terminal").children) e.inert = e !== $("copying");
  $("links").scrollTop = 0;
  // Opens where the terminal was.
  const at = document.createRange();
  at.selectNodeContents(now);
  $("copy-text").scrollTop = 0;
  $("copy-text").scrollTop = buffer.viewportY === buffer.baseY ? $("copy-text").scrollHeight
    : at.getBoundingClientRect().top - $("copy-text").getBoundingClientRect().top - 12;
}
function taken(row) {
  for (const r of $("links").children) { r.classList.toggle("done", r === row); r.querySelector("use").setAttribute("href", r === row ? "#done" : "#copy"); }
}
function closeCopy() {
  $("copying").hidden = true;
  $("copy-text").replaceChildren();
  $("links").replaceChildren();
  for (const e of $("terminal").children) e.inert = false;
}
$("take").onclick = openCopy;
$("all").onclick = () => { Phone.copy($("copy-text").textContent); taken(null); };
// A long press, before xterm takes it for a right click.
$("screen").addEventListener("contextmenu", event => { event.preventDefault(); event.stopPropagation(); touch = null; openCopy(); }, true);

// Fingers: one scrolls, two change the letter size.
let touch = null;
const apart = e => Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
$("screen").addEventListener("touchstart", e => {
  touch = e.touches.length === 2 ? { apart: apart(e), size: current.term.options.fontSize } : { x: e.touches[0].clientX, y: e.touches[0].clientY };
}, { passive: true });
$("screen").addEventListener("touchmove", e => {
  const t = current;
  if (!t || !touch) return;
  if (touch.apart && e.touches.length === 2) {
    t.term.options.fontSize = Math.round(Math.min(24, Math.max(8, touch.size * apart(e) / touch.apart)));
    return;
  }
  if (touch.y === undefined) return;
  const { clientX, clientY } = e.touches[0], height = t.term.options.fontSize * 1.3, lines = Math.trunc((touch.y - clientY) / height);
  $("screen").scrollLeft += touch.x - clientX;
  touch.x = clientX;
  if (!lines) return;
  touch.y -= lines * height;
  if (t.term.modes.mouseTrackingMode !== "none") send(t, `\x1b[<${lines > 0 ? 65 : 64};1;1M`.repeat(Math.abs(lines)));
  else if (t.term.buffer.active.type === "alternate") send(t, keyBytes(lines > 0 ? "B" : "A", t.term.modes.applicationCursorKeysMode).repeat(Math.abs(lines)));
  else t.term.scrollLines(lines);
}, { passive: true });
$("screen").addEventListener("touchend", () => {
  if (touch?.apart && current) { localStorage.fontSize = current.term.options.fontSize; claim(current).catch(() => {}); }
  touch = null;
}, { passive: true });
let settle;
new ResizeObserver(() => { clearTimeout(settle); settle = setTimeout(() => { if (current?.live) claim(current).catch(() => {}); }, 250); }).observe($("screen"));
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (current) current.term.options.theme = theme(); });

async function close() {
  const t = current;
  if (!t || t.over) return t && next();
  if (!await sure(`¿Cerrar ${t.row.name}?`, "Se corta lo que esté corriendo ahí.", "Cerrar") || current !== t) return;
  try { await call(t.computer.id, "term_close", { terminal_id: t.row.id }); t.over = true; if (current === t) next(); }
  catch (e) { if (current === t) status(e.code === "outcome_unknown" ? "La PC no confirmó el cierre." : failure(e.code), true); }
}
/** The tab beside the one that closed, or the list. */
function next() {
  const t = current, all = tabs(), at = all.findIndex(r => r.id === t.row.id), beside = all[at + 1] ?? all[at - 1], state = seen.get(t.computer.id);
  if (state?.rows) state.rows = state.rows.filter(r => r.id !== t.row.id);
  if (beside) go(t.computer, beside); else leave();
}
function go(computer, row) { if (current) drop(); enter(computer, row); }
function leave() { drop(); show("list"); }
function drop() {
  const t = current;
  if (t.over) { drafts.delete(t.row.id); known.delete(t.row.id); }
  else { drafts.set(t.row.id, $("text").value); known.set(t.row.id, seenLinks(t, written(t)).slice(0, 50)); }
  current = null;
  closeCopy();
  if (open && !t.over) call(t.computer.id, "leave", { terminal_id: t.row.id }).catch(() => {});
  t.term.dispose();
  $("text").value = "";
}
function back() {
  if ($("open").open) { $("open").close(); return true; }
  if ($("confirm").open) { $("confirm").close("no"); return true; }
  if (screen === "terminal" && !$("copying").hidden) { closeCopy(); return true; }
  if (screen === "terminal") { leave(); return true; }
  if (screen === "link" && computers.length) { show("list"); return true; }
  return false;
}
for (const b of document.querySelectorAll(".back")) b.onclick = back;

$("unlock").onclick = () => Phone.unlock();
function lockedScreen(text, button) {
  $("locked-text").textContent = text;
  $("unlock").hidden = !button;
  for (const s of document.querySelectorAll("section")) s.hidden = s.id !== "locked";
}
/** The terminal of a notification that was touched, once there is a link. */
let going = null;
async function follows() {
  const { computer, terminal } = going, c = computers.find(c => c.id === computer);
  going = null;
  if (!c || current?.row.id === terminal) return;
  const list = await call(c.id, "term_list").catch(() => null);
  const row = list && rows(list).find(r => r.id === terminal);
  if (!row || !open || screen === "locked") return;
  go(c, row);
}
const home = () => computers.length ? "list" : "link";
window.app = {
  answer(n, json) { const done = asked.get(n); asked.delete(n); done?.(JSON.parse(json)); },
  back,
  event(name, detail) {
    if (name === "text") { document.documentElement.style.fontSize = `${100 * detail}%`; return; }
    if (name === "update") { tellUpdate(`Descargando ${detail} %`); return; }
    if (name === "open") {
      open = true;
      seen.clear();
      show(screen === "locked" ? home() : screen);
      if (going) follows();
      return;
    }
    if (name === "go") { going = JSON.parse(detail); if (open) follows(); return; }
    if (name === "notices") {
      if (detail === "refused") return tellList("Android no permite avisos de esta app. Activalos en los ajustes del celular.");
      watcher = detail;
      paintNotices();
      for (const c of computers) if (open) watch(c);
      return tellList(watcher ? "Avisos activados." : "Avisos apagados.");
    }
    open = false;
    if (current) { current.live = false; status("Reconectando…", true); }
    if (name === "closed") return stopCamera();
    if (name === "key_lost") {
      watcher = ""; paintNotices();
      computers = []; screen = "locked"; current = null;
      return lockedScreen("Cambió el bloqueo del celular. Desbloqueá y vinculá la PC otra vez.", true);
    }
    lockedScreen(name === "no_lock" ? "Poné un PIN o huella en Android para usar la app." : detail ? "No se pudo desbloquear. Probá de nuevo." : "", true);
  },
};
