import { KEYS, bytes, chunks, control, failure, keyBytes, pasted, rows } from "./logic.js";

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
  if (answer.err) throw Object.assign(new Error(answer.err.code), { code: answer.err.code });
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
    remove.setAttribute("aria-label", `Quitar ${c.name}`);
    remove.append(icon("trash"));
    remove.onclick = () => forget(c);
    head.append(el("h2", "", c.name), remove);
    box.append(head);
    if (!state) box.append(el("p", "muted", "Conectando…"));
    else if (state.error) {
      box.append(el("p", "error", failure(state.error)));
      if (c.at) box.append(el("p", "muted", `Última conexión: ${new Date(c.at).toLocaleString("es-AR", { dateStyle: "short", timeStyle: "short" })}`));
    } else if (!state.rows.length) box.append(el("p", "muted", "No hay terminales abiertas."));
    else for (const r of state.rows) {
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
  if (!open || screen !== "list") return;
  for (const c of computers) {
    if (busy.has(c.id)) continue;
    busy.add(c.id);
    Promise.all([call(c.id, "term_list"), call(c.id, "native_activity", { sample: false }).catch(() => null)])
      .then(([list, activity]) => {
        const first = !seen.get(c.id)?.rows;
        seen.set(c.id, { rows: rows(list, activity?.sessions) });
        if (first) { c.at = Date.now(); save(); }
      }, e => { if (e.code !== "locked") seen.set(c.id, { error: e.code === "outcome_unknown" ? "unreachable" : e.code }); })
      .finally(() => { busy.delete(c.id); if (screen === "list") draw(); });
  }
}
setInterval(refresh, 3000);

async function forget(c) {
  $("question").textContent = `¿Quitar ${c.name}?`;
  $("detail").textContent = "Para usarla otra vez hay que vincularla con otro código.";
  $("confirm").returnValue = "no";
  $("confirm").showModal();
  await new Promise(done => { $("confirm").onclose = done; });
  if ($("confirm").returnValue !== "yes") return;
  computers = computers.filter(other => other !== c);
  seen.delete(c.id);
  save();
  show(computers.length ? "list" : "link");
}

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
  say("Aceptá el celular en la PC.");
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
  $("state").classList.toggle("error", !!wrong);
  const live = !!current?.live;
  for (const e of document.querySelectorAll("#keys button, #write button, #text")) e.disabled = !live;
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
let ctrl = false;
function setCtrl(on) { ctrl = on; $("ctrl").setAttribute("aria-pressed", on); }

function enter(computer, row) {
  const term = new Terminal({ fontSize: Number(localStorage.fontSize) || 13, fontFamily: "monospace", scrollback: 1000, disableStdin: true, theme: theme(), linkHandler: { activate() {} }, cursorBlink: false, overviewRuler: { width: 6 } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  current = { computer, row, term, fit, live: false, over: false, size: null, sending: Promise.resolve() };
  $("title").textContent = row.name;
  $("screen").replaceChildren();
  show("terminal");
  setCtrl(false);
  // ponytail: xterm's own keyboard and its answers to queries are not used; the computer already answers them.
  term.open($("screen"));
  status("Conectando…");
  follow(current);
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
        await claim(t);
        const s = await call(t.computer.id, "term_screen", { terminal_id, scrollback_lines: 500 });
        if (current !== t) return;
        t.term.reset();
        if (s.available) { adopt(t, s.size); await write(t, bytes(s.repaint)); from = s.at; }
        else from = 0;
        t.live = true;
        status("Conectado");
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
    if (t.size && t.own && (t.size.rows !== t.own.rows || t.size.cols !== t.own.cols)) await claim(t).catch(() => {});
    for (const data of chunks(text)) {
      try { await call(t.computer.id, "term_write", { terminal_id: t.row.id, data }); }
      catch (e) { t.live = false; if (current === t) status(failure(e.code), true); return false; }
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

function leave() {
  const t = current;
  current = null;
  if (open && !t.over) call(t.computer.id, "leave", { terminal_id: t.row.id }).catch(() => {});
  t.term.dispose();
  $("text").value = "";
  show("list");
}
function back() {
  if ($("confirm").open) { $("confirm").close("no"); return true; }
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
const home = () => computers.length ? "list" : "link";
window.app = {
  answer(n, json) { const done = asked.get(n); asked.delete(n); done?.(JSON.parse(json)); },
  back,
  event(name, detail) {
    if (name === "text") { document.documentElement.style.fontSize = `${100 * detail}%`; return; }
    if (name === "open") {
      open = true;
      seen.clear();
      show(screen === "locked" ? home() : screen);
      return;
    }
    open = false;
    if (current) { current.live = false; status("Reconectando…", true); }
    if (name === "closed") return stopCamera();
    if (name === "key_lost") {
      computers = []; screen = "locked"; current = null;
      return lockedScreen("Cambió el bloqueo del celular. Desbloqueá y vinculá la PC otra vez.", true);
    }
    lockedScreen(name === "no_lock" ? "Poné un PIN o huella en Android para usar la app." : detail ? "No se pudo desbloquear. Probá de nuevo." : "", true);
  },
};
