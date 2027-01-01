import { THEMES } from "./themes.js";
import { KEYS, MORE, asks, choice, words, bytes, chunks, control, copied, failure, groups, joined, keyBytes, links, matching, newer, ofProject, pasted, pieces, quoted, rich, rows, usage, wav, whole } from "./logic.js";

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
const seen = new Map(); // computer id → { rows, usage, error }
let open = false, screen = "locked", current = null;
let going = null; // the terminal of a notification that was touched, once there is a link

function show(name) {
  screen = name;
  // Only a link uncovers what the lock screen hides.
  if (!open && !$("locked").hidden) return;
  for (const s of document.querySelectorAll("section")) s.hidden = s.id !== name;
  if (name !== "link") stopCamera();
  $("link").querySelector(".back").hidden = !computers.length;
  if (name === "list") refresh();
  draw();
}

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
function reading(m) {
  const e = el("span", "", m ? `${m.name} ` : "");
  if (m) e.append(el("b", m.level, m.text));
  return e;
}
// Theme: the ones of the window, or light and dark with the system.
const night = matchMedia("(prefers-color-scheme: dark)");
function theme() { return THEMES.find(t => t.id === (localStorage.theme || (night.matches ? "dark" : "light"))) ?? THEMES[0]; }
function wear() {
  const { page, dark, terminal } = theme(), root = document.documentElement.style;
  for (const [name, color] of Object.entries(page)) root.setProperty(`--${name}`, color);
  root.colorScheme = dark ? "dark" : "light";
  Phone.ground(localStorage.theme ? page.bg : "", !dark);
  if (current) current.term.options.theme = { ...terminal, overviewRulerBorder: "#00000000" };
}
wear();
night.addEventListener("change", () => { wear(); draw(); });
// Menu: every terminal by project, what can be opened and the rest of the app.
const menu = $("menu"), still = matchMedia("(prefers-reduced-motion: reduce)");
const saved = new Map(), folds = new Map(); // computer id → its launches, or why there are none; its list of them, shown or not
let shown = localStorage.pc ?? null, picking = false, opening = null, trouble = null, drawn = ""; // `shown`: the computer the menu is on
const same = (a, c, id) => a?.pc === c.id && a.id === id;
/** The drawing that goes before a name. */
function tile(what) {
  const e = el("i", `tile ${what}`);
  e.ariaHidden = "true";
  e.append(icon(what));
  return e;
}
function item(kind, name, hint, act) {
  const b = el("button", `item ${kind}`);
  b.append(tile(kind.split("-")[0] || "prompt"), el("span", "", name));
  if (hint) b.append(el("small", "", hint));
  b.onclick = act;
  return b;
}
const waiting = c => (seen.get(c.id)?.rows ?? []).filter(r => r.kind === "waiting").length;
/** Turns the menu to one computer; the terminal on screen stays. */
function turn(c) {
  moves++;
  if (pc() !== c) trail = [{ page: ["home"], at: 0 }];
  shown = c.id;
  picking = false;
  trouble = null;
  draw();
  $("computers").scrollTop = 0;
  localStorage.pc = c.id;
  readLaunches(c);
}
function readLaunches(c) {
  call(c.id, "launches").then(list => saved.set(c.id, list), e => { if (!Array.isArray(saved.get(c.id))) saved.set(c.id, { error: failure(e.code) }); }).then(draw);
}
function entry(c, id, name, full, run) {
  const now = same(opening, c, id), b = item("plus", name, now ? "Abriendo…" : full ? "Acceso total" : "", () => launch(c, id, run));
  b.classList.toggle("full", full && !now);
  b.disabled = !!opening;
  return same(trouble, c, id) ? [b, el("p", "error", trouble.text)] : [b];
}
function openings(c) {
  const launches = saved.get(c.id), fresh = () => call(c.id, "term_create", { size: { rows: 24, cols: 80 } }).then(t => ({ id: t.terminal_id, name: "Terminal" }));
  return [...entry(c, "", "Terminal nueva", false, fresh), ...Array.isArray(launches)
    ? launches.flatMap(l => entry(c, l.id, l.name, l.full_access, start(c, l)))
    : [el("p", launches ? "error" : "", launches ? `No se pudieron leer los lanzamientos. ${launches.error}` : "Leyendo los lanzamientos…")]];
}
const start = (c, l, root) => () => call(c.id, "launch", { id: l.id, root }).then(t => ({ id: t.terminal_id, name: t.title || l.name }));
/** The terminals of a computer by project, or why there are none. */
function terminals(c) {
  const state = seen.get(c.id);
  if (!state) return [el("p", "", "Conectando…")];
  if (state.error) return [el("p", "error", failure(state.error)), ...c.at ? [el("p", "", `Última conexión: ${new Date(c.at).toLocaleString("es-AR", { dateStyle: "short", timeStyle: "short" })}`)] : []];
  if (!state.rows.length) return [el("p", "", "No hay terminales abiertas.")];
  return [...groups(state.rows)].flatMap(([folder, all]) => [el("h3", "", folder), ...all.flatMap(r => terminal(c, r))]);
}
function terminal(c, r) {
  const b = item(r.kind, r.name, r.text, () => { closeMenu(); if (current?.row.id !== r.id) go(c, r); });
  if (current?.row.id === r.id) b.setAttribute("aria-current", "true");
  b.oncontextmenu = event => { event.preventDefault(); close(c, r); };
  return same(trouble, c, r.id) ? [b, el("p", "error", trouble.text)] : [b];
}
function draw() {
  drawTitle();
  drawPage();
  if (!menu.open) return;
  const now = JSON.stringify([shown, picking, computers, [...seen], [...saved], opening, trouble, current?.row.id]);
  if (now === drawn) return;
  drawn = now;
  const several = computers.length > 1, elsewhere = computers.filter(c => c.id !== shown).reduce((sum, c) => sum + waiting(c), 0);
  $("menu-title").textContent = computers.find(c => c.id === shown)?.name ?? "";
  $("pc").disabled = !several;
  $("pc").setAttribute("aria-expanded", picking);
  $("pc").querySelector("i").textContent = elsewhere || "";
  $("pc").querySelector("i").hidden = !elsewhere || picking;
  $("pcs").hidden = !several || !picking;
  $("pcs").replaceChildren(...computers.map(c => {
    const some = waiting(c), off = seen.get(c.id)?.error, b = item("computer-item", c.name, some ? `${some} te ${some > 1 ? "esperan" : "espera"}` : off ? "Sin conexión" : "", () => turn(c));
    b.classList.toggle("waiting", some > 0);
    if (c.id === shown) b.setAttribute("aria-current", "true");
    return b;
  }));
  const at = $("computers").scrollTop;
  $("computers").replaceChildren(...computers.filter(c => c.id === shown).map(c => {
    const box = el("div", "computer"), fold = el("details");
    box.append(item("home", "Inicio", "", () => { closeMenu(); travel(["home"]); if (current) drop(); show("list"); }), ...terminals(c));
    if (seen.get(c.id)?.rows) {
      fold.open = folds.get(c.id) ?? true;
      fold.ontoggle = () => folds.set(c.id, fold.open);
      fold.append(el("summary", "", "Abrir"), ...openings(c));
      box.append(fold);
    }
    return box;
  }));
  $("computers").scrollTop = at;
}
/** The bar over the terminal, and what there is to see in the menu. */
function drawTitle() {
  const all = [...seen.values()].flatMap(s => s.rows ?? []);
  const row = current && (all.find(r => r.id === current.row.id) ?? current.row), others = all.filter(r => r.kind === "waiting" && r.id !== row?.id).length;
  if (row) {
    $("name").textContent = row.name;
    $("about").textContent = row.text || row.folder || "";
    $("about").className = row.kind ?? "";
    const meters = seen.get(current.computer.id)?.usage?.agents[row.id];
    $("usage").hidden = !meters;
    $("usage").replaceChildren(...(meters ?? []).map(reading));
  }
  for (const b of document.querySelectorAll(".burger")) {
    b.querySelector("i").textContent = others || "";
    b.querySelector("i").hidden = !others;
    b.setAttribute("aria-label", ["Menú", others && `${others} te ${others > 1 ? "esperan" : "espera"}`].filter(Boolean).join(", "));
  }
}
let moves = 0; // how many times the owner went somewhere else
/** Leaves a request in the field of a terminal, after what was being written there. */
function leaveWritten(id, request) {
  const add = text => text ? `${text}\n${request}` : request;
  if (current?.row.id !== id) return drafts.set(id, add(drafts.get(id)));
  $("text").value = add($("text").value);
}
async function launch(c, id, run, request) {
  const inMenu = menu.open;
  if (opening) return;
  const from = moves;
  opening = { pc: c.id, id };
  trouble = null;
  draw();
  try {
    const made = await run();
    opening = null;
    if (request) leaveWritten(made.id, request);
    // Closing the menu, or leaving the page, is not wanting to go there any more.
    if (open && moves === from && (inMenu ? menu.open : screen === "list" && !menu.open)) { closeMenu(); go(c, { ...made, fresh: true }); }
  } catch (e) {
    trouble = { pc: c.id, id, text: e.code === "outcome_unknown" ? "La PC no confirmó. Fijate en Terminales si se abrió antes de repetir." : e.text || failure(e.code) };
  }
  opening = null;
  draw();
}

// The menu comes in from the side, by itself or with the finger.
let motion = null;
function slide(from, to, done) {
  motion?.cancel();
  menu.style.transform = "";
  motion = menu.animate([{ transform: `translateX(${from}px)` }, { transform: `translateX(${to}px)` }], { duration: still.matches ? 0 : 200, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)", fill: "forwards" });
  motion.onfinish = () => { motion?.cancel(); motion = null; done?.(); };
}
/** `from`: where a finger is bringing it from; without one it comes in whole. */
function openMenu(from) {
  if (screen === "locked" || !$("locked").hidden || menu.open && !motion) return;
  $("text").blur();
  drawn = "";
  if (!menu.open) menu.showModal();
  if (from === undefined) slide(-menu.offsetWidth, 0); else menu.style.transform = `translateX(${from}px)`;
  turn(current?.computer ?? computers.find(waiting) ?? computers.find(c => seen.get(c.id)?.rows) ?? computers[0]);
  refresh();
}
function closeMenu(from = 0) { moves++; if (menu.open) slide(from, -menu.offsetWidth, () => { menu.close(); }); }
menu.addEventListener("cancel", event => { event.preventDefault(); closeMenu(); });
menu.addEventListener("click", event => { if (event.target === menu && event.clientX > menu.offsetWidth) closeMenu(); });
$("menu-close").onclick = () => closeMenu();
function pick(on) { picking = on; draw(); }
$("pc").onclick = event => { event.stopPropagation(); pick(!picking); };
// A touch anywhere else only puts the list away.
menu.addEventListener("click", event => { if (picking && !$("pcs").contains(event.target) && !$("menu-close").contains(event.target)) { event.stopPropagation(); event.preventDefault(); pick(false); } }, true);
for (const b of document.querySelectorAll(".burger")) b.onclick = () => openMenu();
let pull = null;
menu.addEventListener("touchstart", e => { pull = e.touches.length === 1 ? { x: e.touches[0].clientX, y: e.touches[0].clientY, dx: 0, way: null } : null; }, { passive: true });
menu.addEventListener("touchmove", e => {
  if (!pull) return;
  const dx = e.touches[0].clientX - pull.x, dy = e.touches[0].clientY - pull.y;
  if (!pull.way && Math.hypot(dx, dy) > 10) pull.way = -dx > Math.abs(dy) ? "side" : "scroll";
  if (pull.way === "side") { pull.dx = Math.min(0, dx); menu.style.transform = `translateX(${pull.dx}px)`; }
}, { passive: true });
for (const end of ["touchend", "touchcancel"]) menu.addEventListener(end, () => {
  if (pull?.way === "side") { if (pull.dx < -60) closeMenu(pull.dx); else slide(pull.dx, 0); }
  pull = null;
});
/** What `plus` is for: the menu, at what can be opened in this computer. */
function openAt() {
  openMenu();
  folds.set(shown, true);
  $("computers").querySelector("details")?.setAttribute("open", "");
  $("computers").querySelector("details")?.scrollIntoView({ block: "start" });
}
$("launch").onclick = openAt;

// Pages: what there is besides the terminals. Each step of the trail is a page and where it was left.
let trail = [{ page: ["home"], at: 0 }], painted = "";
const place = () => trail.at(-1);
const facts = new Map(); // what was asked to a computer → { ok } or { error }; what was read shows while it is asked again
const asking = new Map(), PASSING = ["unreachable", "outcome_unknown", "internal", "busy"]; // the last question of each one
const pc = () => computers.find(c => c.id === shown) ?? computers[0];
const factKey = (c, op, params) => JSON.stringify([c.id, op, params]);
/** Gives the code of what failed, if anything. */
function learn(c, op, params = {}) {
  const key = factKey(c, op, params);
  const mine = Symbol(), last = () => asking.get(key) === mine;
  asking.set(key, mine);
  return call(c.id, op, params).then(ok => { if (last()) facts.set(key, { ok }); }, e => {
    // Without a link what was read stays; what the computer no longer has does not.
    if (last() && e.code !== "locked" && !(facts.get(key)?.ok && PASSING.includes(e.code))) facts.set(key, { error: e.code === "bad_request" ? "Ya no está en la PC." : e.text || failure(e.code) });
    return e.code;
  }).then(failed => { draw(); return failed; });
}
const fact = (c, op, params = {}) => facts.get(factKey(c, op, params));
/** What each page asks for when it is opened. */
const NEEDS = {
  home: () => [], open: () => [], pc: () => [], theme: () => [], settings: () => [["settings"]],
  projects: () => [["projects"]], project: id => [["project", { id }], ["chapter", { id, name: MAP }]], items: id => [["project", { id }], ["arsenal"]], chapter: (id, name) => [["chapter", { id, name }]],
  arsenal: () => [["arsenal"]], area: () => [["arsenal"]], sheet: key => [["sheet", { id: key }]],
  presets: () => [["presets"]], preset: () => [["presets"], ["arsenal"]],
};
function arrive() {
  const c = pc(), [name, ...rest] = place().page;
  if (!c || !open) return;
  for (const [op, params] of NEEDS[name](...rest)) learn(c, op, params);
  if (name === "open") readLaunches(c);
}
function visit(...page) {
  moves++;
  place().at = $("page").scrollTop;
  trail.push({ page, at: 0 });
  arrive();
  draw();
  $("where").focus({ preventScroll: true });
}
/** Another page in the place of this one: the way back is the same. */
function swap(...page) { trail.pop(); trail.push({ page, at: 0 }); moves++; arrive(); draw(); $("where").focus({ preventScroll: true }); }
function leave() { moves++; trail.pop(); arrive(); draw(); }
function travel(page) { moves++; trail = [{ page, at: 0 }]; arrive(); }

function line(drawing, name, about, end, act, className = "") {
  const b = el("button", `row ${className}`), text = el("div");
  text.append(el("b", "", name), ...[about].flat().filter(Boolean).map(a => a instanceof Node ? a : el("span", "", a)));
  if (drawing) b.append(tile(drawing));
  b.append(text);
  if (end) b.append(el("small", "", end));
  if (act) b.onclick = act; else b.disabled = true;
  return b;
}
/** A terminal in a page: held, it is closed. */
function session(c, r, where = "") {
  const b = line(r.kind || "prompt", r.name, r.kind === "waiting" ? el("span", "", [r.text, where].filter(Boolean).join(" en ")) : where, r.kind === "waiting" ? "" : r.text, () => go(c, r), r.kind);
  b.dataset.key = r.id;
  b.oncontextmenu = event => { event.preventDefault(); close(c, r); };
  return same(trouble, c, r.id) ? [b, remark(trouble.text, true)] : [b];
}
/** Rows in one frame, under its name. */
function frame(title, rows) {
  const e = el("div", "frame");
  if (title) e.append(el("h3", "", title));
  e.append(...rows);
  return rows.length ? e : "";
}
const part = text => el("h3", "part", text);
const remark = (text, wrong) => el("p", wrong ? "note error" : "note", text);
/** What a page draws from an answer: until it comes, or if it fails, a line says so. */
function from(answer, make) {
  if (answer?.ok) return make(answer.ok);
  return [remark(answer?.error ?? "Leyendo…", !!answer?.error)];
}
function fancy(tag, className, text) {
  const e = el(tag, className);
  e.append(...rich(text).map(([kind, part]) => kind ? el(kind, "", part) : document.createTextNode(part)));
  return e;
}
const count = (n, one, many) => n === 1 ? `1 ${one}` : `${n} ${many}`;
const day = seconds => new Date(seconds * 1000).toLocaleDateString("es-AR", { day: "numeric", month: "numeric" });
const alive = c => seen.get(c.id)?.rows ?? [];
/** The skills of a project or a preset, with what each one is for. */
function skills(c, items) {
  const known = fact(c, "arsenal")?.ok ?? [];
  return items.map(({ name, installed }) => {
    const entry = known.find(e => e.name === name && /^(skill|package)\//.test(e.key));
    return line("", name, installed === false ? el("span", "gone", "Ya no está instalada") : entry?.line, "", entry && installed !== false ? () => visit("sheet", entry.key, name) : null, "plain");
  });
}
function askReport(c, p) {
  const id = `report ${p.id}`, first = !p.chapters.length;
  return async () => {
    if (await sure(first ? `¿Generar el informe de ${p.name}?` : `¿Actualizar el informe de ${p.name}?`,
      `Se abre ${p.agent} con el pedido escrito y vos lo enviás. ${first ? "Tarda unos minutos y gasta entre 150 y 250 mil tokens del plan." : "Rehace solo los temas que cambiaron."}`, "Abrir", false)) launch(c, id, start(c, p, p.root), p.request);
  };
}
const TOPICS = { overview: "book", architecture: "agents", decisions: "fork", classes: "class", sequences: "sequence", states: "states", api: "code", data: "data", design: "palette", security: "shield", risks: "alert" };
const MAP = "architecture";
/** The projects, first those with most going on: the order stays while the page is open. */
function ordered(c, all) {
  const step = place(), rank = p => { const open = ofProject(alive(c), p.root); return open.some(r => r.kind === "waiting") ? 2 : open.length ? 1 : 0; };
  step.order ??= all.toSorted((a, b) => rank(b) - rank(a)).map(p => p.id);
  const at = p => (step.order.indexOf(p.id) + 1) || Infinity;
  return all.toSorted((a, b) => at(a) === at(b) ? 0 : at(a) - at(b));
}
/** Asks for the drawings that are missing or of an earlier report, one at a time: each one is a process in the
 *  computer. One that did not arrive is asked for again a while later, as the link may be back. */
async function sketch(c) {
  const step = place(), asked = step.asked ??= new Map();
  if (step.sketching) return;
  step.sketching = true;
  const key = p => JSON.stringify([p.id, p.root, p.written_at]);
  while (open && screen === "list" && place() === step && pc() === c) {
    const p = fact(c, "projects")?.ok?.find(p => p.map && !(asked.get(key(p)) > Date.now()));
    if (!p) break;
    const failed = await learn(c, "chapter", { id: p.id, name: MAP });
    asked.set(key(p), failed === "locked" || PASSING.includes(failed) ? Date.now() + 10000 : Infinity);
    if (!failed) { step.sketched = (step.sketched ?? 0) + 1; draw(); }
  }
  step.sketching = false;
}
/** The architecture of a project without its words, as it is too small to read them. */
function map(c, id, root, small) {
  // The launch may open another project since it was drawn; an earlier version does not say which one it is, and goes without.
  const kept = fact(c, "chapter", { id, name: MAP })?.ok, drawn = kept?.root === root && kept.blocks.find(b => b.type === "drawing");
  if (!drawn) return null;
  const { accent, strong } = theme().page, image = el("img", "map");
  image.src = picture(drawn.svg.replace(/<text[^]*?<\/text>/g, ""), `svg{color:${accent}!important}.b{fill:${small ? accent : strong};fill-opacity:${small ? 0.6 : 1};stroke:${accent};stroke-opacity:1}path,rect,line,polyline{stroke-width:2.5px!important}`);
  image.alt = "";
  return image;
}
// It comes for a light or a dark system, and here the theme may be another.
const picture = (svg, style) => `data:image/svg+xml,${encodeURIComponent(svg.replace(/<\/svg>$/, `<style>${style}</style></svg>`))}`;
const PAGES = {
  home: c => {
    const all = seen.get(c.id)?.rows, first = r => r.kind === "waiting";
    return [c.name, [
      ...all?.length ? [...all.filter(first), ...all.filter(r => !first(r))].flatMap(r => session(c, r, r.folder)) : [box("computer", terminals(c))],
    ]];
  },
  open: c => ["Abrir", [box("computer", openings(c))]],
  pc: c => ["Cambiar de PC", computers.map(o => {
    const some = waiting(o), other = o.id !== c.id;
    return line("computer", o.name, "", !other ? "En uso" : some ? count(some, "te espera", "te esperan") : seen.get(o.id)?.error ? "Sin conexión" : "", () => { turn(o); travel(["home"]); draw(); }, some && other ? "waiting" : "");
  })],
  settings: c => ["Ajustes", [
    frame("Este celular", [
      line("palette", "Tema", "", localStorage.theme ? theme().name : "Como el sistema", () => visit("theme")),
      letters(),
      toggle("bell", "Avisos", "Cuando un agente termina o te espera", !!watcher, switchNotices),
    ]),
    frame(c.name, from(fact(c, "settings"), all => all.flatMap(s => {
      const [name, drawing] = PREFERENCES[s.name] ?? [], busy = same(changing, c, s.name);
      return name ? [line(drawing, name, "", busy ? "Guardando…" : s.options.find(o => o.value === s.value)?.label, () => choose(c, s, name)), ...same(trouble, c, `setting ${s.name}`) ? [remark(trouble.text, true)] : []] : [];
    }))),
    frame("Conexión", [
      line("scanner", "Vincular otra PC", "", "", () => { say(""); show("link"); }),
      line("trash", `Quitar ${c.name}`, "", "", () => forget(c)),
    ]),
    remark(`Versión ${Phone.version()}${update ? ", hay una nueva" : ""}`),
  ]],
  theme: () => ["Tema", [box("themes", [null, ...THEMES].map(t => {
    const own = t ?? THEMES.find(o => o.id === (night.matches ? "dark" : "light")), b = el("button"), sample = el("i");
    sample.style.backgroundColor = own.page.bg;
    sample.append(...["text", "muted", "accent", "ok"].map(name => { const u = el("u"); u.style.backgroundColor = own.page[name]; return u; }));
    b.append(sample, el("span", "", t?.name ?? "Como el sistema"));
    b.setAttribute("aria-pressed", (localStorage.theme || "") === (t?.id ?? ""));
    b.onclick = () => { if (t) localStorage.theme = t.id; else delete localStorage.theme; wear(); draw(); };
    return b;
  }))]],
  projects: c => ["Proyectos", from(fact(c, "projects"), all => {
    if (!all.length) return [remark("No hay proyectos guardados. Se agregan en la PC, en Workspace.")];
    return ordered(c, all).map(p => {
      const open = ofProject(alive(c), p.root), news = open.find(r => r.kind === "waiting") ?? open.find(r => r.kind === "done") ?? open.find(r => r.kind === "working");
      const about = p.changed ? el("span", "gone", count(p.changed, "tema cambió", "temas cambiaron")) : el("span", "", !p.written_at ? "Sin informe" : p.changed === 0 ? "Informe al día" : `Informe del ${day(p.written_at)}`);
      const row = line("", p.name, about, news ? news.text : open.length ? count(open.length, "abierta", "abiertas") : "", () => visit("project", p.id, p.name), `big ${news?.kind === "waiting" ? "calling" : news?.kind ?? ""}`);
      row.dataset.key = p.id;
      row.prepend(box("cover", [p.map && map(c, p.id, p.root, true) || (p.map && !fact(c, "chapter", { id: p.id, name: MAP }) ? "" : icon("folder"))]));
      return row;
    });
  })],
  project: (c, id, name) => {
    const p = fact(c, "project", { id })?.ok;
    if (!p) return [name, from(fact(c, "project", { id }))];
    const open = ofProject(alive(c), p.root), now = same(opening, c, p.id), asking = same(opening, c, `report ${p.id}`), drawing = p.chapters.some(t => t.id === MAP) && map(c, p.id, p.root);
    const buttons = [action(now ? "Abriendo…" : `Abrir ${p.agent ?? "terminal"}`, () => launch(c, p.id, start(c, p)), "primary", !!opening)];
    if (p.request) {
      const b = action(asking ? "Abriendo…" : p.chapters.length ? "Actualizar" : "Generar informe", askReport(c, p), "", !!opening);
      b.prepend(icon("refresh"));
      if (p.chapters.length) b.setAttribute("aria-label", "Actualizar informe");
      buttons.push(b);
    }
    const tools = p.items?.length ? [line("tools", "Herramientas", "", String(p.items.length), () => visit("items", p.id, "Herramientas"))] : [];
    const stage = el("button", "stage");
    if (drawing) {
      const { id: t, name: title } = p.chapters.find(t => t.id === MAP);
      stage.append(drawing);
      stage.setAttribute("aria-label", `Ver ${title}`);
      stage.onclick = () => visit("chapter", p.id, t, title);
    }
    return [name, [
      ...drawing ? [stage] : [],
      ...p.chapters.length ? [el("p", "note", `Informe del ${day(p.written_at)}${p.chapters.some(t => t.review) ? "" : ", al día"}`),
        box("two", [...p.chapters.map(t => line(TOPICS[t.id] ?? "book", t.name, t.review && el("span", "gone", "Cambió"), "", () => visit("chapter", p.id, t.id, t.name), t.review ? "changed" : "")), ...tools])] : [remark("Sin informe"), ...tools],
      ...open.flatMap(r => session(c, r)),
    ], [
      ...trouble?.pc === c.id && [p.id, `report ${p.id}`].includes(trouble.id) ? [remark(trouble.text, true)] : [],
      ...p.full_access ? [el("p", "note full", "Se abre con acceso total")] : [],
      box("actions", buttons),
    ]];
  },
  items: (c, id, title) => [title, from(fact(c, "project", { id }), p => [frame("", skills(c, p.items ?? []))])],
  chapter: (c, id, name, title) => {
    const p = fact(c, "project", { id })?.ok, all = p?.chapters ?? [], at = all.findIndex(t => t.id === name);
    // To the one beside it without going back: the way back is still the project.
    const beside = (by, side) => {
      const t = all[at + by], b = el("button", side);
      if (!t) return el("span");
      b.append(icon("back"), el("span", "", t.name));
      b.setAttribute("aria-label", `${by < 0 ? "Anterior" : "Siguiente"}: ${t.name}`);
      b.onclick = () => swap("chapter", id, t.id, t.name);
      return b;
    };
    return [title, [...all[at]?.review ? [el("p", "note full", `Cambió el código desde el ${day(p.written_at)}`)] : [], ...from(fact(c, "chapter", { id, name }), t => t.blocks.flatMap(block))],
      at < 0 || all.length < 2 ? [] : [box("beside", [beside(-1, "before"), el("small", "", `${at + 1} de ${all.length}`), beside(1, "after")])]];
  },
  arsenal: c => ["Arsenal", from(fact(c, "arsenal"), all => {
    const step = place(), field = el("input"), list = el("div"), fill = () => {
      step.search = field.value;
      const some = field.value.trim() ? matching(all, field.value) : null;
      list.replaceChildren(...some ? some.length ? some.map(tool) : [remark("Nada coincide.")]
        : [...Map.groupBy(all, area)].map(([name, l]) => {
          const inside = [...new Set(l.map(e => e.group))].join(", ");
          return line("", name, inside === name ? "" : inside, String(l.length), () => visit("area", name), "big");
        }));
    };
    field.type = "search"; field.placeholder = `Buscar entre ${all.length}`; field.setAttribute("aria-label", "Buscar en Arsenal"); field.value = step.search ?? ""; field.oninput = fill;
    fill();
    return [box("search", [field]), list];
  })],
  area: (c, name) => [name, from(fact(c, "arsenal"), all => [...Map.groupBy(all.filter(e => area(e) === name), e => e.group)]
    .map(([group, l]) => frame(group === name ? "" : group, l.map(tool))))],
  sheet: (c, key, name) => [name, from(fact(c, "sheet", { id: key }), s => [
    el("p", "note strong", s.line), ...s.used ? [remark(s.used)] : [], ...s.description ? [remark(s.description)] : [], ...s.sections.flatMap(section)])],
  presets: c => ["Presets", from(fact(c, "presets"), all => [
    ...all.presets.map(p => line("", p.name, p.items.map(i => i.name).join(", "), String(p.items.length), () => visit("preset", p.id, p.name), "big")),
    ...all.projects.length ? [part("De un proyecto")] : [],
    ...all.projects.map(p => line("", p.name, "", String(p.count), () => visit("items", p.id, p.name), "big")),
  ])],
  preset: (c, id, name) => [name, from(fact(c, "presets"), all => {
    const p = all.presets.find(p => p.id === id);
    return p ? [...p.description ? [remark(p.description)] : [], frame("Herramientas", skills(c, p.items))] : [remark("Ese preset ya no está.")];
  })],
};
const TABS = [["projects", "folder", "Proyectos"], ["arsenal", "tools", "Arsenal"], ["home", "home", "Inicio"], ["presets", "sliders", "Presets"], ["settings", "gear", "Ajustes"]];
$("tabs").append(...TABS.map(([page, drawing, name]) => {
  const b = el("button"), badge = el("em");
  badge.hidden = true;
  b.append(tile(drawing), el("span", "", name), badge);
  b.dataset.page = page;
  b.onclick = () => { if (place().page[0] !== page) { travel([page]); draw(); } else $("page").scrollTo({ top: 0, behavior: still.matches ? "auto" : "smooth" }); };
  return b;
}));
/** The letter of the terminals here; two fingers on one change it too. */
function letters() {
  const size = Number(localStorage.fontSize) || 13, row = box("row", [tile("letters"), box("", [el("b", "", "Letra de la terminal")])]), steps = el("div", "steps");
  const step = (drawing, name, by) => { const b = el("button", "icon"); b.append(icon(drawing)); b.setAttribute("aria-label", name); b.disabled = size + by < 8 || size + by > 24; b.onclick = () => { localStorage.fontSize = size + by; draw(); }; return b; };
  steps.append(step("minus", "Achicar la letra", -1), el("output", "", String(size)), step("plus", "Agrandar la letra", 1));
  row.append(steps);
  return row;
}
function toggle(drawing, name, about, on, act) {
  const b = line(drawing, name, about, "", act);
  b.setAttribute("role", "switch");
  b.setAttribute("aria-checked", on);
  b.append(el("i", "switch"));
  return b;
}
// The preferences of the window that can be changed from here.
const PREFERENCES = { theme: ["Tema", "palette"], font: ["Tamaño de letra", "letters"], cursor: ["Cursor", "prompt"], language: ["Idioma", "globe"] };
let changing = null;
function choose(c, setting, name) {
  if (changing) return;
  $("choices-title").textContent = `${name} en ${c.name}`;
  $("choices-note").hidden = setting.name !== "language";
  $("choices-note").textContent = "Se ve al volver a abrir Wyss Console en la PC.";
  $("options").replaceChildren(...setting.options.map(o => {
    const b = line("", o.label, "", "", () => { $("choices").close(); if (o.value !== setting.value) change(c, setting.name, o.value); });
    if (o.value === setting.value) { b.setAttribute("aria-current", "true"); b.append(icon("done")); }
    return b;
  }));
  $("choices").showModal();
  $("options").querySelector("[aria-current]")?.scrollIntoView({ block: "center" });
}
$("choices").addEventListener("click", event => { if (event.target === $("choices")) $("choices").close(); });
async function change(c, name, value) {
  const key = factKey(c, "settings", {});
  changing = { pc: c.id, id: name };
  trouble = null;
  draw();
  try {
    const ok = await call(c.id, "setting", { name, value });
    asking.set(key, null); // what was being read is from before
    facts.set(key, { ok });
  } catch (e) {
    trouble = { pc: c.id, id: `setting ${name}`, text: e.code === "outcome_unknown" ? "La PC no confirmó el cambio." : e.text || failure(e.code) };
    if (e.code === "outcome_unknown") learn(c, "settings");
  }
  changing = null;
  draw();
}
function box(className, inside) { const e = el("div", className); e.append(...inside); return e; }
function action(text, act, className, off = false) { const b = el("button", className, text); b.onclick = act; b.disabled = off; return b; }
// The areas of Arsenal in the computer; one from before them only has groups.
const area = e => e.area ?? e.group;
const tool = e => line("", e.name, e.line, "", () => visit("sheet", e.key, e.name), "plain");
/** Where it was read: the file and its line, as in the computer. */
const cited = cite => el("code", "cite", (cite ?? "").split("/").at(-1));
function note(text, more = [], cite) {
  const e = box("entry", [text, ...more]);
  if (cite) e.append(cited(cite));
  return e;
}
/** A part of a skill's sheet. */
function section(s) {
  const wide = (s.rows[0]?.length ?? 0) > 2, rows = s.rows.map(row => {
    if (row.length > 1 && row.slice(1).every(cell => !cell)) return el("h3", "", row[0]);
    return wide ? note(fancy("b", "", row[0]), row.slice(1).filter(Boolean).map(cell => fancy("p", "", cell))) : box("pair", row.map(cell => fancy("span", "", cell)));
  });
  return [frame(s.heading, [...s.text ? [note(fancy("span", "", s.text))] : [], ...s.items.map(i => note(fancy("span", "", i))), ...s.steps.map((i, n) => note(fancy("span", "", `${n + 1}. ${i}`))), ...rows])];
}
/** A part of a report. */
function block(b) {
  if (b.type === "text") return [frame(b.title, [...b.paragraph ? [note(el("span", "", b.paragraph))] : [], ...b.points.map(p => note(el("span", "", p.text), [], p.cite))])];
  if (b.type === "table") return [frame(b.title, b.rows.map(r => note(el("b", "", r.cells[0]), r.cells.slice(1).flatMap((cell, i) => cell ? [el("small", "", b.columns[i + 1]), el("p", "", cell)] : []), r.cite)))];
  if (b.type === "drawing") {
    const open = el("button", "drawing"), image = el("img");
    image.src = picture(b.svg, `svg{color:${theme().page.text}!important}`);
    image.alt = b.title;
    open.setAttribute("aria-label", `Ampliar ${b.title}`);
    open.append(image);
    open.onclick = () => enlarge(image);
    return [frame(b.title, [open])];
  }
  if (b.type === "api") return [frame(b.title, b.protocol.map(f => box("pair", [el("span", "", f.name), el("span", "", f.value)]))), ...[...Map.groupBy(b.operations, o => o.group)].map(([group, all]) => frame(group, all.map(o => {
    const fold = el("details", "entry");
    fold.append(el("summary", "", o.name), el("p", "", o.summary), ...[["Parámetros", o.parameters], ["Respuesta", o.response], ["Errores", o.errors]].filter(([, l]) => l.length).flatMap(([n, l]) => [el("b", "", n), ...l.map(x => el("code", "", x))]), cited(o.cite));
    return fold;
  })))];
  if (b.type === "colors") return [frame(b.title, b.colors.map(c => { const s = el("i", "swatch"); s.style.backgroundColor = c.value; return box("pair color", [s, el("span", "", c.name), el("code", "", c.value)]); }))];
  return [];
}
function drawPage() {
  const c = pc();
  if (!c || screen !== "list") return;
  const [name, ...rest] = place().page;
  const now = JSON.stringify([place().page, trail.length, c.id, c.name, computers.length, NEEDS[name](...rest).map(([op, params]) => fact(c, op, params)),
    ["home", "open", "pc", "projects", "project"].includes(name) && [[...seen].map(([id, s]) => [id, s.rows, s.error]), saved.get(c.id), opening], trouble,
    name === "projects" && place().sketched, name === "chapter" && fact(c, "project", { id: rest[0] }), localStorage.theme, night.matches, name === "settings" && [watcher, changing, localStorage.fontSize, !!update]]);
  const step = place(), news = computers.filter(o => o.id !== c.id).reduce((sum, o) => sum + waiting(o), 0);
  $("update").hidden = !update || name !== "home";
  $("open-new").hidden = name !== "home" || !seen.get(c.id)?.rows;
  $("device").hidden = name !== "home" || computers.length < 2;
  $("device").setAttribute("aria-label", news ? `Cambiar de PC, ${count(news, "te espera", "te esperan")} en otra` : "Cambiar de PC");
  $("device").querySelector("i").hidden = !news;
  $("device").querySelector("i").textContent = news || "";
  const plans = seen.get(c.id)?.usage?.plans ?? [], here = waiting(c);
  $("foot").hidden = trail.length > 1;
  $("plans").hidden = !plans.length;
  $("plans").replaceChildren(...plans.flatMap(([title, all]) => [el("span", "", title), ...all.map(reading)]));
  for (const b of $("tabs").children) {
    if (b.dataset.page === name) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
    const badge = b.dataset.page === "home" && name !== "home" && here;
    b.querySelector("em").hidden = !badge;
    b.querySelector("em").textContent = badge || "";
    b.setAttribute("aria-label", b.querySelector("span").textContent + (badge ? `, ${count(here, "te espera", "te esperan")}` : ""));
  }
  if (name === "projects") sketch(c);
  if (now === painted) return;
  // A redraw of the same page keeps where it was; going to another one takes it to where it was left.
  const at = drawPage.step === step ? $("page").scrollTop : step.at, focus = drawPage.step === step ? focused() : null;
  painted = now;
  drawPage.step = step;
  const [title, body, dock = []] = PAGES[name](c, ...rest);
  $("where").textContent = title;
  $("list").querySelector(".back").hidden = trail.length < 2;
  $("page").replaceChildren(...body);
  $("dock").replaceChildren(...dock);
  $("dock").hidden = !dock.length;
  $("page").scrollTop = at;
  focus?.();
}
/** What takes the focus back to the same control after a redraw: they are told apart by what they open, or by their name. */
function focused() {
  const was = document.activeElement, place = was.closest("#dock") ? "#dock button" : "#page :is(button, input, summary)";
  const all = () => [...$("list").querySelectorAll(place)], label = e => e.dataset.key ?? (e.querySelector("b, span") ?? e).textContent;
  if (!$("list").contains(was)) return null;
  const twin = all().filter(e => label(e) === label(was)).indexOf(was), name = label(was), marked = [was.selectionStart, was.selectionEnd, was.selectionDirection];
  return () => {
    const now = all().filter(e => label(e) === name)[twin];
    now?.focus({ preventScroll: true });
    if (marked[0] != null) now?.setSelectionRange(...marked);
  };
}
$("device").onclick = () => visit("pc");
$("open-new").onclick = () => visit("open");

// A drawing in full: two fingers change its size and one moves it, as Android scrolls anything.
let zoomed = null;
function enlarge(image) {
  const picture = $("picture");
  picture.src = image.src;
  picture.alt = image.alt;
  $("zoom").showModal();
  zoomed = { width: image.naturalWidth, scale: 1 };
  resize(Math.max(1, $("canvas").clientWidth / image.naturalWidth));
  $("canvas").scrollTo(($("canvas").scrollWidth - $("canvas").clientWidth) / 2, 0);
}
function resize(scale, x = 0, y = 0) {
  const pane = $("canvas"), before = zoomed.scale;
  zoomed.scale = Math.min(4, Math.max(Math.min(1, pane.clientWidth / zoomed.width), scale));
  const by = zoomed.scale / before, left = (pane.scrollLeft + x) * by - x, top = (pane.scrollTop + y) * by - y;
  $("picture").style.width = `${zoomed.width * zoomed.scale}px`;
  pane.scrollTo(left, top);
}
let pinch = null;
$("canvas").addEventListener("touchstart", e => { pinch = e.touches.length === 2 ? { apart: apart(e), scale: zoomed.scale } : null; }, { passive: true });
$("canvas").addEventListener("touchmove", e => {
  if (!pinch || e.touches.length !== 2) return;
  e.preventDefault();
  resize(pinch.scale * apart(e) / pinch.apart, (e.touches[0].clientX + e.touches[1].clientX) / 2, (e.touches[0].clientY + e.touches[1].clientY) / 2);
}, { passive: false });
$("canvas").addEventListener("touchend", () => { pinch = null; });
$("zoom-close").onclick = () => $("zoom").close();

const busy = new Set();
let ticks = 0;
/** The terminal on screen asks for its own computer; the others only every now and then, for who waits there. */
function refresh(all = true) {
  if (!open || screen !== "list" && !current) return;
  for (const c of current && !menu.open && !all ? [current.computer] : computers) {
    if (busy.has(c.id)) continue;
    busy.add(c.id);
    Promise.all([call(c.id, "term_list"), call(c.id, "native_activity", { sample: false }).catch(() => null)])
      .then(([list, activity]) => {
        const first = !seen.get(c.id)?.rows;
        seen.set(c.id, { rows: rows(list, activity?.sessions), usage: activity ? usage(activity, Date.now() / 1000) : seen.get(c.id)?.usage });
        if (first) { c.at = Date.now(); save(); offer(c); }
        watch(c);
      }, e => { if (e.code !== "locked") seen.set(c.id, { error: e.code === "outcome_unknown" ? "unreachable" : e.code }); })
      .finally(() => { busy.delete(c.id); draw(); });
  }
}
setInterval(() => refresh(++ticks % 5 === 0), 3000);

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
  if (update?.id === c.id && !updating) { update = null; }
  if (current?.computer === c) drop();
  if (shown === c.id && computers.length) turn(computers[0]);
  if (!computers.length) show("link");
  draw();
}

// News: the computer learns the key that only hears them.
let watcher = Phone.watcher();
function watch(c) {
  if ((c.watcher ?? "") === watcher) return;
  const now = watcher;
  call(c.id, "watcher", { id: now || null }).then(() => { c.watcher = now; save(); }, () => {});
}
async function switchNotices() {
  if (watcher) { if (await sure("¿Apagar los avisos?", "El celular deja de avisarte cuando un agente termina o te espera.", "Apagar", false)) Phone.notices(false); }
  else if (await sure("¿Activar los avisos?", "Te avisa cuando un agente termina o te espera, también con la app cerrada. Deja una conexión abierta y gasta algo de batería.", "Activar", false)) Phone.notices(true);
}
let quiet;
function tellList(text) {
  $("list-text").textContent = text;
  $("list-text").hidden = false;
  clearTimeout(quiet);
  quiet = setTimeout(() => { $("list-text").hidden = true; }, 6000);
}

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
  if (updating || !newer(app, update && !update.failed ? update.code : Phone.version())) return;
  update = { ...app, id: c.id };
  tellUpdate(OFFER);
  draw();
}
$("update").querySelector("button").onclick = async event => {
  const button = event.currentTarget;
  updating = button.disabled = true;
  tellUpdate("Descargando…");
  const answer = await ask("update", update.id, update.size);
  updating = button.disabled = false;
  // One that could not be downloaded leaves its place to what another computer offers.
  update.failed = !!answer.err && answer.err.code !== "no_permission";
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
$("paste").onsubmit = event => { event.preventDefault(); stopCamera(); link($("link-code").value.trim()); };
async function link(code) {
  if (linking) return;
  linking = true;
  say(`Aceptá el celular en la PC solo si ahí dice ${Phone.check()}.`);
  const answer = await ask("pair", code);
  linking = false;
  $("link-code").value = "";
  if (answer.err) return say(failure(answer.err.code), true);
  const { id, name } = answer.ok;
  computers = [...computers.filter(c => c.id !== id), { id, name }];
  seen.delete(id);
  save();
  say("");
  if (screen === "link") { turn(computers.at(-1)); travel(["home"]); show("list"); }
}

// Terminal
let told = null; // what notice() says: coming back from another app connects again, and that does not take it away
function status(text, wrong) {
  if (text === "Conectado" && told) [text, wrong] = told;
  $("state").textContent = text;
  $("state").classList.toggle("quiet", text === "Conectado");
  $("state").classList.toggle("error", !!wrong);
  const live = !!current?.live;
  for (const e of document.querySelectorAll(".keys button:not(#take, #rest), #write > button, #text")) e.disabled = !live;
}
/** Something to know that does not stop the terminal: it goes away by itself. */
function notice(text, wrong = true) {
  const mine = told = [text, wrong];
  status(text, wrong);
  setTimeout(() => { if (told !== mine) return; told = null; if (current?.live && $("state").textContent === text) status("Conectado"); }, 6000);
}
const drafts = new Map(), known = new Map(), photos = new Map(); // terminal id → what was being written; its links; the photos and files to send

let ctrl = false;
function setCtrl(on) { ctrl = on; $("ctrl").setAttribute("aria-pressed", on); }
function setMore(on) { $("more").hidden = !on; $("rest").setAttribute("aria-expanded", on); setCtrl(false); }

function enter(computer, row) {
  const term = new Terminal({ fontSize: Number(localStorage.fontSize) || 13, fontFamily: "monospace", scrollback: 1000, disableStdin: true, theme: { ...theme().terminal, overviewRulerBorder: "#00000000" }, linkHandler: { activate() {} }, cursorBlink: false, overviewRuler: { width: 6 } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  // Only right after something was sent from here: what runs by itself does not touch what the phone has copied.
  term.parser.registerOscHandler(52, data => {
    const text = copied(data);
    if (text && current?.term === term && Date.now() - current.sent < 10000) { Phone.copy(text); notice("Copiado en el celular.", false); }
    return true;
  });
  current = { computer, row, term, fit, live: false, over: false, size: null, widths: new Set(), sending: Promise.resolve(), sent: 0 };
  if (row.fresh) answerFor(current);
  told = null;
  closeCopy();
  $("text").value = drafts.get(row.id) ?? "";
  drawPhotos();
  drawVoice();
  $("screen").replaceChildren();
  show("terminal");
  refresh();
  setMore(false);
  $("screen").scrollLeft = 0;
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
/** The most the computer gives a terminal: a bigger number only fills the memory. */
const MOST = 512;
function adopt(t, size) {
  if (!size) return;
  size = { rows: Math.min(size.rows, MOST), cols: Math.min(size.cols, MOST) };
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
    t.sent = Date.now();
    for (const data of chunks(text)) {
      try { await call(t.computer.id, "term_write", { terminal_id: t.row.id, data }); }
      catch (e) { t.live = false; t.unsure = e.code === "outcome_unknown"; if (current === t) status(failure(e.code), true); t.sent = 0; return false; }
    }
    return true;
  });
  t.sending = job;
  return job;
}
/** The arrows and the delete key work on the text being written; without one, on the terminal. */
function edit(action) {
  const field = $("text");
  if (!action || !field.value || document.activeElement !== field) return false;
  if (action === "delete") document.execCommand("delete");
  else getSelection().modify("move", ...action.split(" "));
  return true;
}
/** Once per touch, and again and again while it is held. Each one waits for the last: none is left over on release. */
function press(key, act) {
  let finger = 0, held = false;
  key.addEventListener("pointerdown", async () => {
    const mine = ++finger;
    held = false;
    await sleep(400);
    while (mine === finger && !key.disabled && current) { held = true; await Promise.all([act(), sleep(60)]); }
  });
  for (const end of ["pointerup", "pointercancel", "pointerleave"]) key.addEventListener(end, () => { finger++; });
  key.onclick = () => { if (!held) act(); held = false; };
}
for (const [place, keys] of [["rest", KEYS], ["take", MORE]]) for (const [name, sequence, action, drawing] of keys) {
  const key = el("button", "", drawing ? undefined : name);
  key.type = "button";
  if (drawing) { key.append(icon(drawing)); key.setAttribute("aria-label", name); }
  if (sequence === null) { key.id = "ctrl"; key.setAttribute("aria-pressed", "false"); key.onclick = () => { setCtrl(!ctrl); if (ctrl) $("text").focus(); }; }
  else {
    // Not between two attachments of a message: an Enter there would send half of it.
    const act = () => edit(action) || current && !current.pasting && send(current, keyBytes(sequence, current.term.modes.applicationCursorKeysMode));
    if (action) press(key, act); else key.onclick = act;
  }
  $(place).before(key);
}
// Keeps the keyboard open while keys are pressed.
for (const key of document.querySelectorAll(".keys button")) key.addEventListener("pointerdown", event => event.preventDefault());
$("rest").onclick = () => setMore($("more").hidden);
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
for (const b of $("write").querySelectorAll("button")) b.onpointerdown = event => event.preventDefault();
$("write").onsubmit = async event => {
  event.preventDefault();
  const t = current;
  if (!t?.live || t.busy) return;
  t.term.scrollToBottom();
  t.busy = true;
  try {
    // What is written from here on is for the next message.
    const text = $("text").value, attached = !!photos.get(t.row.id)?.length;
    $("text").value = "";
    // Enter goes apart: together, some programs take it as part of a paste.
    const sent = await sendPhotos(t) && (!text || await send(t, pasted(text, t.term.modes.bracketedPasteMode)));
    if (!sent) putBack(t.row.id, text);
    // PowerShell, which takes no pastes, would run the file: there Enter is for the owner to press.
    else if (!attached || t.term.modes.bracketedPasteMode) await send(t, "\r");
  } finally { t.busy = false; }
};

/** What could not be sent goes before what was written meanwhile, also when its terminal is not the one in sight. */
function putBack(id, text) {
  if (current?.row.id === id) $("text").value = joined(text, $("text").value);
  else drafts.set(id, joined(text, drafts.get(id) ?? ""));
}

// Photos and voice: they go to a folder of the computer.
const upload = async (c, kind, base64, name, wanted = () => true) => {
  let kept = { id: null };
  for (const [from, data] of pieces(base64)) if (wanted()) kept = await call(c.id, "send", { kind, id: kept.id, name, from, data });
  return kept;
};
const MANY = 5, HEAVY = 28_000_000; // in one message: how many, and how much: 20 MB in base64, all of it in memory
$("photo").onclick = () => {
  const id = current.row.id, from = act => () => { $("choices").close(); act(); };
  if (photos.get(id)?.length >= MANY) return notice(`Van hasta ${MANY} por mensaje.`);
  $("choices-title").textContent = "Mandar";
  $("choices-note").hidden = true;
  $("options").replaceChildren(line("camera-shot", "Sacar una foto", "", "", from(() => Phone.photo(true, id))), line("picture-file", "Elegir de la galería", "", "", from(() => Phone.photo(false, id))), line("file", "Elegir un archivo", "", "", from(() => Phone.file(id))));
  $("choices").showModal();
};
const PHOTO = { refused: "Permitile la cámara a Wyss Console en los ajustes de Android.", none: "No hay una app para eso en el celular.", unreadable: "No se pudo leer.", too_big: "Ese archivo es muy grande: van hasta 20 MB.", empty: "Ese archivo está vacío." };
/** `detail`: the terminal it was chosen for, which may no longer be the one in sight, a line break and what came. */
function arrived(detail, file) {
  const end = detail.indexOf("\n"), id = detail.slice(0, end), photo = detail.slice(end + 1), list = photos.get(id) ?? [];
  if (PHOTO[photo]) { if (current) notice(PHOTO[photo]); return; }
  if (list.length >= MANY) return;
  if (list.reduce((sum, p) => sum + p.data.length, photo.length) > HEAVY) { if (current) notice("Van hasta 20 MB por mensaje."); return; }
  const cut = photo.indexOf("\n");
  photos.set(id, [...list, file ? { name: photo.slice(0, cut) || "archivo", data: photo.slice(cut + 1) } : { data: photo }]);
  drawPhotos();
}
function drawPhotos() {
  const id = current?.row.id, list = photos.get(id) ?? [];
  $("photos").hidden = !list.length;
  $("photos").replaceChildren(...list.map((p, i) => {
    const box = el("div", p.name && "file"), image = p.name ? el("span", "", p.name) : el("img"), out = el("button", "icon");
    if (p.name) box.append(icon("file"));
    else { image.src = `data:image/jpeg;base64,${p.data}`; image.alt = `Foto ${i + 1}`; }
    out.type = "button";
    out.setAttribute("aria-label", p.name ? `Quitar ${p.name}` : `Quitar la foto ${i + 1}`);
    out.append(icon("close"));
    out.onpointerdown = event => event.preventDefault();
    out.onclick = () => { if (current?.busy) return; photos.set(id, photos.get(id).filter(other => other !== p)); drawPhotos(); };
    box.append(image, out);
    return box;
  }));
}
/** First all of them to the computer and then where each one is, pasted alone: that is how an agent takes an image. */
async function sendPhotos(t) {
  const id = t.row.id, list = photos.get(id) ?? [];
  if (!list.length) return true;
  try {
    for (const [i, p] of list.entries()) {
      if (current === t) status(list.length > 1 ? `Mandando ${i + 1} de ${list.length}…` : p.name ? "Mandando el archivo…" : "Mandando la foto…");
      p.path ??= (await upload(t.computer, p.name ? "file" : "photo", p.data, p.name)).path;
    }
  } catch (e) { if (current === t) notice(`No se mandó. ${failure(e.code)}`); return false; }
  if (current !== t || !t.live) return false;
  status("Conectado");
  t.pasting = true;
  try { while (list.length) {
    if (!await send(t, pasted(quoted(list[0].path), t.term.modes.bracketedPasteMode, true)) || !await send(t, " ")) return false;
    list.shift();
    drawPhotos();
    // Claude Code numbers them as it finishes reading each one: without a pause the second may be the third.
    // ponytail: nothing says when it finished; if a big one ever gets ahead, wait for the screen to change.
    await sleep(600);
  } } finally { t.pasting = false; }
  return current === t;
}

const LONGEST = 5 * 60;
let voice = null; // { row, computer, recorder, sound, base64, since, trouble }
$("speak").onclick = async () => {
  if (voice) return notice(voice.trouble ? `El audio de ${voice.row.name} no se pasó a texto. Entrá ahí para probar de nuevo o descartarlo.` : "Todavía se está pasando a texto el audio anterior.");
  const mine = voice = { row: current.row, computer: current.computer };
  let stream;
  try { stream = await navigator.mediaDevices.getUserMedia({ audio: true }); }
  catch { if (voice === mine) voice = null; return notice("Permitile el micrófono a Wyss Console en los ajustes de Android."); }
  // Its terminal was closed while Android asked.
  if (voice !== mine) { for (const track of stream.getTracks()) track.stop(); return; }
  const parts = [], off = () => { for (const track of stream.getTracks()) track.stop(); };
  let recorder;
  try { (recorder = new MediaRecorder(stream, { mimeType: "audio/webm;codecs=opus", audioBitsPerSecond: 24_000 })).start(); }
  catch { off(); voice = null; return notice("No se pudo grabar en este celular."); }
  mine.recorder = recorder;
  recorder.ondataavailable = event => parts.push(event.data);
  recorder.onstop = () => {
    off();
    clearInterval(mine.clock);
    if (voice !== mine) return;
    mine.sound = new Blob(parts);
    hear(mine);
  };
  mine.since = performance.now();
  mine.clock = setInterval(() => { if (performance.now() - mine.since >= LONGEST * 1000) hush(); drawVoice(); }, 500);
  // Gone to another terminal, or out of the app, while Android asked.
  if (!open || current?.row.id !== mine.row.id) hush();
  drawVoice();
};
/** What was recorded as the computer reads it, in base64. */
async function plain(sound) {
  const heard = await new OfflineAudioContext(1, 1, 16_000).decodeAudioData(await sound.arrayBuffer());
  const reader = new FileReader();
  return new Promise((done, failed) => {
    reader.onload = () => done(reader.result.split(",")[1]);
    reader.onerror = failed;
    reader.readAsDataURL(new Blob([wav(heard.getChannelData(0))]));
  });
}
/** Ends the recording and keeps it: what was said is not lost by leaving. */
function hush() { if (voice?.recorder?.state === "recording") voice.recorder.stop(); }
async function hear(mine) {
  mine.trouble = null;
  drawVoice();
  while (!open && voice === mine) await sleep(200);
  try {
    if (voice !== mine) return;
    mine.base64 ??= await plain(mine.sound);
    if (voice !== mine) return;
    const { id } = await upload(mine.computer, "voice", mine.base64, undefined, () => voice === mine);
    if (voice !== mine) return;
    const said = await call(mine.computer.id, "voice", { id });
    if (voice !== mine) return;
    voice = null;
    const here = current?.row.id === mine.row.id;
    if (here) { $("text").value = joined($("text").value, said); $("text").scrollTop = $("text").scrollHeight; }
    else drafts.set(mine.row.id, joined(drafts.get(mine.row.id) ?? "", said));
    if (here && !said) notice("No se escuchó nada en el audio.");
  } catch (e) { if (voice === mine) mine.trouble = failure(e.code); }
  drawVoice();
}
function drawVoice() {
  const on = !!voice?.recorder && voice.row.id === current?.row.id, recording = on && voice.recorder.state === "recording", trouble = on && voice.trouble;
  $("voice").hidden = !on;
  if (!on) return;
  const seconds = Math.floor((performance.now() - voice.since) / 1000);
  $("voice-text").textContent = trouble || (recording ? "Grabando" : "Pasando a texto…");
  $("voice-text").classList.toggle("error", !!trouble);
  $("voice-time").hidden = !recording;
  $("voice-time").textContent = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  $("voice-done").hidden = !recording && !trouble;
  $("voice-done").setAttribute("aria-label", trouble ? "Probar de nuevo" : "Terminar y pasar a texto");
  $("voice-done").querySelector("use").setAttribute("href", trouble ? "#refresh" : "#done");
}
$("voice-done").onclick = () => voice.trouble ? hear(voice) : hush();
/** Throws the audio away. */
function silence() { const { recorder } = voice; voice = null; if (recorder?.state === "recording") recorder.stop(); drawVoice(); }
$("voice-cancel").onclick = silence;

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

// Fingers: up and down scrolls, to the right brings the menu, a tap writes and two change the letter size.
let touch = null, glide = 0;
const apart = e => Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY);
function scroll(t, lines) {
  if (t.term.modes.mouseTrackingMode === "none" && t.term.buffer.active.type !== "alternate") return t.term.scrollLines(lines);
  // The program scrolls by itself, far away: what the finger adds meanwhile goes together.
  t.turn = (t.turn ?? 0) + lines;
  if (t.turning) return;
  t.turning = true;
  (async () => {
    while (t.turn && current === t && t.live) {
      const n = Math.max(-20, Math.min(20, t.turn));
      t.turn = 0;
      await send(t, (t.term.modes.mouseTrackingMode !== "none" ? `\x1b[<${n > 0 ? 65 : 64};1;1M` : keyBytes(n > 0 ? "B" : "A", t.term.modes.applicationCursorKeysMode)).repeat(Math.abs(n)));
    }
    t.turn = 0;
    t.turning = false;
  })();
}
const height = t => t.term.options.fontSize * 1.3;
function coast(t, speed) {
  let left = 0, last = performance.now();
  const step = now => {
    if (current !== t || Math.abs(speed) < 0.05) return;
    left += speed * (now - last);
    speed *= 0.996 ** (now - last);
    last = now;
    const lines = Math.trunc(left / height(t));
    if (lines) { left -= lines * height(t); t.term.scrollLines(lines); }
    glide = requestAnimationFrame(step);
  };
  glide = requestAnimationFrame(step);
}
$("screen").addEventListener("touchstart", e => {
  cancelAnimationFrame(glide);
  const { clientX, clientY } = e.touches[0];
  touch = e.touches.length === 2 ? { apart: apart(e), size: current.term.options.fontSize }
    : { x: clientX, y: clientY, fromX: clientX, fromY: clientY, at: e.timeStamp, start: e.timeStamp, speed: 0, way: null };
}, { passive: true });
$("screen").addEventListener("touchmove", e => {
  const t = current;
  if (!t || !touch) return;
  if (touch.apart) {
    if (e.touches.length === 2) t.term.options.fontSize = Math.round(Math.min(24, Math.max(8, touch.size * apart(e) / touch.apart)));
    return;
  }
  const { clientX, clientY } = e.touches[0], dx = clientX - touch.fromX, dy = clientY - touch.fromY, box = $("screen");
  if (!touch.way) {
    if (Math.hypot(dx, dy) < 10) return;
    touch.way = Math.abs(dy) > Math.abs(dx) * 0.7 ? "scroll" : dx > 0 && box.scrollLeft <= 0 ? "menu" : "pan";
    if (touch.way === "menu") openMenu(-1000);
    touch.x = clientX;
  }
  if (touch.way === "pan") { box.scrollLeft += touch.x - clientX; touch.x = clientX; return; }
  if (touch.way === "menu") { touch.dx = Math.min(0, dx - menu.offsetWidth); menu.style.transform = `translateX(${touch.dx}px)`; return; }
  const moved = touch.y - clientY, time = Math.max(1, e.timeStamp - touch.at);
  touch.speed = touch.speed * 0.6 + moved / time * 0.4;
  touch.at = e.timeStamp;
  touch.y = clientY;
  touch.rest = (touch.rest ?? 0) + moved;
  const lines = Math.trunc(touch.rest / height(t));
  if (lines) { touch.rest -= lines * height(t); scroll(t, lines); }
}, { passive: true });
function lift(e) {
  const was = touch, t = current;
  touch = null;
  if (!was || !t) return;
  if (was.way === "menu") { if (e.type === "touchend" && was.dx > -menu.offsetWidth * 0.75) slide(was.dx, 0); else closeMenu(was.dx); return; }
  if (was.apart) { localStorage.fontSize = t.term.options.fontSize; claim(t).catch(() => {}); return; }
  if (e.type === "touchcancel") return;
  if (was.way === "scroll") {
    if (e.timeStamp - was.at < 60 && t.term.modes.mouseTrackingMode === "none" && t.term.buffer.active.type !== "alternate") coast(t, was.speed);
  } else if (!was.way && e.timeStamp - was.start < 350) {
    // The clicks that Android makes up from a tap would take the focus away again.
    e.preventDefault();
    if (document.activeElement === $("text")) $("text").blur(); else $("text").focus();
  }
}
$("screen").addEventListener("touchend", lift);
$("screen").addEventListener("touchcancel", lift);
let settle;
new ResizeObserver(() => { clearTimeout(settle); settle = setTimeout(() => { if (current?.live) claim(current).catch(() => {}); }, 250); }).observe($("screen"));

// Reply: what the terminal of a notification asks, answered without going into it.
const PAST = 500;
let reply = null; // { computer, row, last, busy }
/** The screen of a terminal as text, with what scrolled away above it and without taking its size. */
async function peek(c, id) {
  const s = await call(c.id, "term_screen", { terminal_id: id, scrollback_lines: PAST });
  if (s.available && s.input == null) throw Object.assign(new Error("not_allowed"), { code: "not_allowed" }); // an older computer
  if (!s.available || s.parser?.fidelity !== "exact") throw Object.assign(new Error("no_screen"), { code: "no_screen" });
  const term = new Terminal({ rows: Math.min(s.size.rows, MOST), cols: Math.min(s.size.cols, MOST), scrollback: PAST });
  await new Promise(done => term.write(bytes(s.repaint), done));
  const buffer = term.buffer.active, top = buffer.baseY, all = Array.from({ length: top + term.rows }, (_, i) => buffer.getLine(i)?.translateToString(true) ?? "");
  const { applicationCursorKeysMode: cursor, bracketedPasteMode: paste } = term.modes;
  term.dispose();
  return { lines: all.slice(top), cursor, paste, seen: { at: s.at, input: s.input }, ...asks(all, top) };
}
/** Only for the sheet on screen: closed, covered or changed for another one, nothing else is sent. */
async function type(r, text, { seen }) {
  for (const [i, data] of chunks(text).entries()) {
    if (reply !== r || !open) throw Object.assign(new Error("closed"), { code: "closed" });
    await call(r.computer.id, "term_write", { terminal_id: r.row.id, data, ...i ? {} : { seen } });
  }
}
async function openReply(computer, row) {
  const mine = reply = { computer, row, last: null, next: null, busy: false, look: () => peek(computer, row.id), type: (text, now) => type(mine, text, now), wait: () => sleep(250) };
  $("reply-name").textContent = row.name;
  $("reply-field").value = "";
  $("reply-text").textContent = "";
  drawReply("Leyendo…");
  $("reply").showModal();
  try { mine.last = await mine.look(); } catch (e) { if (reply === mine) drawReply(e.code === "no_screen" ? "No se pudo leer. Mirá la terminal." : failure(e.code), true); return; }
  if (reply === mine) drawReply(row.text);
}
function drawReply(state, wrong) {
  const { last, busy } = reply, options = last && !last.hard ? last.options : [];
  $("reply-state").textContent = state;
  $("reply-state").classList.toggle("error", !!wrong);
  $("reply-text").hidden = !last;
  if (last) $("reply-text").textContent = last.text.join("\n");
  $("answers").replaceChildren(...options.map((o, i) => {
    const b = el("button", o.on ? "primary" : "secondary");
    b.append(el("b", "", o.name), ...o.about ? [el("span", "", o.about)] : []);
    b.onclick = () => answering(r => choice(r, i));
    b.disabled = busy;
    return b;
  }));
  $("reply-write").hidden = !last || last.hard;
  for (const e of $("reply-write").elements) e.disabled = busy;
  $("reply-text").scrollTop = $("reply-text").scrollHeight;
}
/** One answer at a time. What could not be confirmed is never sent again by itself. */
async function answering(act) {
  const r = reply;
  if (!r?.last || r.busy) return;
  r.busy = true;
  drawReply("Enviando…");
  let trouble;
  try { trouble = await act(r); } catch (e) { trouble = e.code === "outcome_unknown" ? "La PC no confirmó. Mirá la terminal antes de repetir." : failure(e.code); }
  if (reply !== r) return;
  r.busy = false;
  if (trouble) return drawReply(trouble, true);
  if (r.next) { r.last = r.next; r.next = null; $("reply-field").value = ""; return drawReply("Te pregunta algo más"); }
  closeReply();
  tellList("Enviado a la terminal.");
  Phone.leave();
}
function closeReply() { reply = null; $("reply").close(); }
// It comes late: by then another notification may have opened it again.
$("reply").addEventListener("close", () => { if (!$("reply").open) reply = null; });
$("reply-close").onclick = closeReply;
$("reply-open").onclick = () => { const { computer, row } = reply; closeReply(); go(computer, row); };
$("reply-write").onsubmit = event => {
  event.preventDefault();
  const text = $("reply-field").value.trim();
  if (text) answering(r => words(r, text));
};

async function close(c, r) {
  if (!await sure(`¿Cerrar ${r.name}?`, "Se corta lo que esté corriendo ahí.", "Cerrar")) return;
  try {
    await call(c.id, "term_close", { terminal_id: r.id });
    const state = seen.get(c.id);
    if (state?.rows) state.rows = state.rows.filter(other => other.id !== r.id);
    if (current?.row.id === r.id) { current.over = true; closeMenu(); drop(); show("list"); }
    gone(r.id);
    draw();
  } catch (e) { trouble = { pc: c.id, id: r.id, text: e.code === "outcome_unknown" ? "La PC no confirmó el cierre." : failure(e.code) }; draw(); }
}
function go(computer, row) { moves++; if (current) drop(); enter(computer, row); }
/** What was kept of a terminal that is no longer there. */
function gone(id) {
  for (const kept of [drafts, known, photos]) kept.delete(id);
  if (voice?.row.id === id) silence();
}
function drop() {
  const t = current;
  hush();
  if (t.over) gone(t.row.id);
  else { drafts.set(t.row.id, $("text").value); known.set(t.row.id, seenLinks(t, written(t)).slice(0, 50)); }
  current = null;
  closeCopy();
  if (open && !t.over) call(t.computer.id, "leave", { terminal_id: t.row.id }).catch(() => {});
  t.term.dispose();
  $("text").value = "";
}
function back() {
  if (!$("locked").hidden) return false;
  if ($("confirm").open) { $("confirm").close("no"); return true; }
  if (menu.open && picking) { pick(false); return true; }
  if (menu.open) { closeMenu(); return true; }
  if (screen === "terminal" && !$("copying").hidden) { closeCopy(); return true; }
  for (const d of [$("reply"), $("zoom"), $("choices")]) if (d.open) { d.close(); return true; }
  // To the page it was opened from, and from there up to the start.
  if (screen === "terminal") { drop(); show("list"); return true; }
  if (screen === "link" && computers.length) { show("list"); return true; }
  if (screen === "list" && trail.length > 1) { leave(); return true; }
  if (screen === "list" && place().page[0] !== "home") { travel(["home"]); draw(); return true; }
  return false;
}
for (const b of document.querySelectorAll(".back")) b.onclick = back;

$("unlock").onclick = () => Phone.unlock();
function lockedScreen(text, button) {
  $("locked-text").textContent = text;
  $("unlock").hidden = !button;
  // They go over everything, and they name the terminals.
  motion?.cancel();
  motion = null;
  for (const d of document.querySelectorAll("dialog[open]")) d.close();
  for (const s of document.querySelectorAll("section")) s.hidden = s.id !== "locked";
}
let touched = 0;
async function follows() {
  const { computer, terminal, reply: answer } = going, c = computers.find(c => c.id === computer);
  const mine = ++touched;
  going = null;
  if (!c) return;
  // What was open is of the page left behind, maybe of another computer.
  const clear = () => { closeMenu(); for (const d of document.querySelectorAll("dialog[open]:not(#menu)")) d.close(); };
  if (!answer && current?.row.id === terminal && current.computer.id === c.id) return clear();
  const [list, activity] = await Promise.all([call(c.id, "term_list").catch(() => null), answer && call(c.id, "native_activity", { sample: false }).catch(() => null)]);
  const row = list && rows(list, activity?.sessions).find(r => r.id === terminal);
  // Another notification touched meanwhile is the one that counts.
  if (!open || screen === "locked" || mine !== touched || !row) return;
  clear();
  if (answer) openReply(c, row); else go(c, row);
}
const home = () => computers.length ? "list" : "link";
window.app = {
  answer(n, json) { const done = asked.get(n); asked.delete(n); done?.(JSON.parse(json)); },
  back,
  event(name, detail) {
    if (name === "text") { document.documentElement.style.fontSize = `${100 * detail}%`; return; }
    if (name === "update") { tellUpdate(`Descargando ${detail} %`); return; }
    if (name === "photo" || name === "file") return arrived(detail, name === "file");
    if (name === "open") {
      open = true;
      seen.clear();
      show(screen === "locked" ? home() : screen);
      if (computers.length) arrive();
      if (going) follows();
      return;
    }
    if (name === "go") { going = JSON.parse(detail); if (open) follows(); return; }
    if (name === "notices") {
      if (detail === "refused") return tellList("Android no permite avisos de esta app. Activalos en los ajustes del celular.");
      watcher = detail;
      for (const c of computers) if (open) watch(c);
      return tellList(watcher ? "Avisos activados." : "Avisos apagados.");
    }
    open = false;
    hush();
    if (current) { current.live = false; status("Reconectando…", true); }
    if (name === "closed") return stopCamera();
    if (name === "covered") return lockedScreen("", false);
    if (name === "key_lost") {
      watcher = "";
      computers = []; screen = "locked"; current = null;
      return lockedScreen("Cambió el bloqueo del celular. Desbloqueá y vinculá la PC otra vez.", true);
    }
    lockedScreen(name === "no_lock" ? "Poné un PIN o huella en Android para usar la app." : detail ? "No se pudo desbloquear. Probá de nuevo." : "", true);
  },
};
