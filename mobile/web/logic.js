// What can be decided without a phone: tested with `pnpm test`.
/** Between folders: the computer may have Linux or Windows. */
const SEPARATOR = /[\\/]/;

export const CHUNK = 4096;

/** Two rows of six, with the place of Copiar at the start of the second: every key in sight and the
 * arrows as in a keyboard. Name, bytes, what it does to the text being written and its icon. */
export const KEYS = [
  ["Esc", "\x1b"], ["Tab", "\t"], ["Ctrl", null], ["Borrar", "\x7f", "delete", "erase"], ["Arriba", "A", "backward line", "up"], ["Enter", "\r"],
  ["Shift Tab", "\x1b[Z"], ["Ctrl C", "\x03"], ["Izquierda", "D", "backward character", "left"], ["Abajo", "B", "forward line", "down"], ["Derecha", "C", "forward character", "right"],
];

/** Arrows change with the mode the program asked for. */
export function keyBytes(sequence, applicationCursor) {
  return /^[A-D]$/.test(sequence) ? (applicationCursor ? "\x1bO" : "\x1b[") + sequence : sequence;
}

/** Ctrl with a letter, or nothing when there is no such key. */
export function control(letter) {
  const code = letter.toUpperCase().charCodeAt(0);
  return letter.length === 1 && code >= 64 && code <= 95 ? String.fromCharCode(code - 64) : null;
}

/** Several lines go as one paste when the program understands it, so a line break does not run them one by one. */
export function pasted(text, bracketed) {
  const clean = text.replaceAll("\x1b", "").replace(/\r?\n/g, "\r");
  return bracketed && clean.includes("\r") ? `\x1b[200~${clean}\x1b[201~` : clean;
}

/** Bytes in requests of a bounded size. */
export function chunks(text) {
  const bytes = [...new TextEncoder().encode(text)], parts = [];
  for (let i = 0; i < bytes.length; i += CHUNK) parts.push(bytes.slice(i, i + CHUNK));
  return parts;
}

export function bytes(base64) {
  return Uint8Array.from(atob(base64), c => c.charCodeAt(0));
}

const SIGNALS = {
  working: ["working", "Trabajando"], done: ["done", "Terminó"],
  question: ["waiting", "Te espera"], blocked: ["waiting", "Te espera"],
};

/** The rows to show, in the computer's order. */
export function rows(terminals, sessions) {
  // Claude Code's travels in its turn and Codex's beside it.
  const signals = new Map((sessions ?? []).map(s => [s.terminal_id, s.turn?.signal ?? s.signal]));
  return terminals.filter(t => t.terminal.state === "running" || t.terminal.state === "starting").map(t => {
    const id = t.terminal.terminal_id, [kind, text] = SIGNALS[signals.get(id)] ?? ["", ""];
    const folder = (t.terminal.cwd ?? "").split(SEPARATOR).filter(Boolean).at(-1) ?? "/";
    const name = t.title || t.native?.agent_name || (t.terminal.shell ?? "").split(SEPARATOR).at(-1).replace(/\.exe$/i, "") || "Terminal";
    return { id, name, folder: t.native?.project || folder, cwd: t.terminal.cwd ?? "", kind, text };
  });
}

const STALE = 15 * 60;
/** One reading as the bar of the computer shows it: rounded down, so 74.9 never reads as the 75 that turns it red. */
function meter(name, used, old) {
  return { name, text: used == null ? "—" : `${Math.floor(used)}%`, level: used == null ? "" : old ? "stale" : used >= 75 ? "danger" : used >= 50 ? "warning" : "" };
}
/** What is used of each plan and, by terminal, of its agent. `now` in seconds. */
export function usage(activity, now) {
  const windows = plan => [["5 h", plan?.five_hours], ["Semana", plan?.weekly]]
    .map(([name, w]) => w && meter(name, w.used, now - w.at >= STALE || w.resets_at != null && w.resets_at <= now));
  const claude = windows(activity.plans?.claude), codex = windows(activity.plans?.codex), of = { claude_code: claude, codex };
  return {
    plans: [["Claude Code", claude], ["Codex", codex]].filter(([, all]) => all.some(Boolean)),
    agents: Object.fromEntries((activity.sessions ?? []).filter(s => s.terminal_id && of[s.agent])
      .map(s => [s.terminal_id, [meter("Contexto", s.context), ...of[s.agent].filter(Boolean)]])),
  };
}

/** By project, each where its first terminal is in the computer. */
export const groups = rows => [...Map.groupBy(rows, r => r.folder)];

// Without the invisible characters that could show another address than the one copied.
const LINK = /https?:\/\/[^\s<>"'`|\\^{}\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u2500-\u259f]+/g;

/** What the next row adds to a link that ends this one, or nothing. The computer redraws a screen
 * without saying which rows wrapped, and programs break long links by themselves and indent the rest.
 * `widths` are those the terminal had. ponytail: a guess; when a link ends right at the edge, the word
 * below may stick to it. */
function rest(row, next, widths) {
  const last = [...row.text.matchAll(LINK)].at(-1);
  if (!next || !last || last.index + last[0].length !== row.text.length) return null;
  const text = next.text.trim(), word = text.split(/\s/)[0], edge = widths.find(w => row.length <= w && row.length >= w - 4);
  if (!edge || !/^[!-~]*\w[!-~]*$/.test(word) || /^https?:/.test(word)) return null;
  const same = row.length === edge && !/^\s/.test(next.text);
  return same || word === text || /[/=&%?_\d]/.test(word) ? text : null;
}

/** What the computer cut from a link that was whole before, when only one fits. */
function cut(row, next, widths, known) {
  const last = row.text.match(LINK)?.at(-1), word = next?.text.trim().split(/\s/)[0];
  if (!last || !row.text.endsWith(last) || !widths.includes(row.length) || known.includes(last)) return null;
  const old = known.filter(url => url.startsWith(last));
  return old.length !== 1 || word && old[0].startsWith(last + word) ? null : old[0].slice(last.length);
}

/** The rows as they were written: what wrapped comes back together, and so does a broken link.
 * `known` are the links seen before in that terminal. */
export function whole(lines, widths, known = []) {
  const rows = [], joined = [];
  lines.forEach((line, at) => { if (line.wrapped && rows.length) rows.at(-1).text += line.text; else rows.push({ at, text: line.text }); });
  for (const row of rows) { row.text = row.text.trimEnd(); row.length = row.text.length; }
  for (const row of rows) {
    const before = joined.at(-1), lost = before ? cut(before, row, widths, known) : null;
    if (lost !== null) { before.text += lost; joined.push(row); continue; }
    const more = before ? rest(before, row, widths) : null;
    if (more === null) joined.push(row);
    else { before.text += more; before.length = row.length; }
  }
  return joined;
}

/** A link without the punctuation of the sentence around it. */
function trimmed(url) {
  const extra = (close, start) => url.split(close).length - url.split(start).length;
  const left = { ")": extra(")", "("), "]": extra("]", "[") };
  let end = url.length;
  for (; end; end--) {
    const last = url[end - 1];
    if (left[last] > 0) left[last]--;
    else if (!/[.,;:!?*]/.test(last)) break;
  }
  return url.slice(0, end);
}

/** The links in those rows, the latest first. */
export function links(rows) {
  const found = rows.flatMap(row => [...row.text.matchAll(LINK)].map(([url]) => trimmed(url)));
  return [...new Set(found.reverse())].filter(url => /\/\/\w/.test(url));
}

/** Whether what a computer offers is newer than this app. A version is the minute of its commit:
 * one from the future is not real, and it would hide the ones that are. */
export const newer = (offer, mine) => Number.isInteger(offer?.code) && offer.size > 0 && offer.code > Number(mine) && offer.code < Date.now() / 60000 + 1440;

export const FAILURES = {
  no_permission: "Permitile a Wyss Console instalar apps y tocá Actualizar otra vez.",
  download: "Se cortó la descarga. Probá otra vez.",
  unreachable: "No se pudo conectar con la PC.",
  not_linked: "Esta PC ya no reconoce el celular. Vinculalo otra vez.",
  code_refused: "El código venció o no fue aceptado. Generá otro en la PC.",
  bad_code: "Ese no es un código de Wyss Console.",
  too_many: "La PC ya tiene 8 celulares. Quitá uno primero.",
  outcome_unknown: "Se cortó la conexión. No se sabe si llegó lo último.",
  busy: "La PC todavía está abriendo otro lanzamiento.",
  needs_approval: "Este lanzamiento no está aprobado. Abrilo una vez en la PC.",
  needs_review: "Cambiaron las instrucciones del proyecto. Abrilo una vez en la PC para revisarlas.",
  not_allowed: "La PC tiene una versión anterior de Wyss Console. Actualizala.",
  host_unavailable: "Wyss Console no está abierto en la PC.",
  too_big: "Es demasiado grande para verlo en el celular.",
  moved: "En la PC ese lanzamiento ahora abre otro proyecto. Volvé a entrar a Proyectos.",
};
export const failure = code => FAILURES[code] ?? "No se pudo completar. Probá de nuevo.";

/** The terminals that are in the folder of a project or inside it. */
export const ofProject = (rows, root) => rows.filter(r => r.cwd === root || r.cwd.startsWith(root) && SEPARATOR.test(r.cwd[root.length]));

const plain = text => (text ?? "").normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
/** The entries of Arsenal with every word, whatever its accents; first those that have it in the name. */
export function matching(entries, words) {
  const all = plain(words).split(/\s+/).filter(Boolean), in_ = (text, list) => list.every(w => plain(text).includes(w));
  return entries.filter(e => in_([e.name, e.line, e.group, e.area].filter(Boolean).join(" "), all)).toSorted((a, b) => in_(b.name, all) - in_(a.name, all));
}

/** A text of a sheet in pieces: `code`, **bold** or neither. */
export const rich = text => text.split(/(`[^`]+`|\*\*.+?\*\*)/).filter(Boolean)
  .map(p => p.length > 2 && p.startsWith("`") && p.endsWith("`") ? ["code", p.slice(1, -1)] : p.length > 4 && p.startsWith("**") && p.endsWith("**") ? ["b", p.slice(2, -2)] : ["", p]);
