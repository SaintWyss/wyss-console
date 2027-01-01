import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { asks, choice, words, sameQuestion, shows, CHUNK, KEYS, MORE, copied, wav, bytes, chunks, control, failure, groups, joined, pieces, quoted, keyBytes, links, newer, pasted, rows, usage, whole, matching, ofProject, rich } from "../web/logic.js";

test("keys", () => {
  assert.equal(keyBytes("A", false), "\x1b[A");
  assert.equal(keyBytes("A", true), "\x1bOA");
  assert.equal(keyBytes("\r", true), "\r");
  assert.equal(control("c"), "\x03");
  assert.equal(control("["), "\x1b");
  for (const no of ["1", "ñ", "ab", ""]) assert.equal(control(no), null);
});

test("a paste cannot end itself and only wraps several lines", () => {
  assert.equal(pasted("ls", true), "ls");
  assert.equal(pasted("a\nb", true), "\x1b[200~a\rb\x1b[201~");
  assert.equal(pasted("a\r\nb", false), "a\rb");
  assert.equal(pasted("a\x1b[201~\nrm", true), "\x1b[200~a[201~\rrm\x1b[201~");
});

test("text is split without losing a byte", () => {
  const text = "ñ€".repeat(3000), parts = chunks(text);
  assert.ok(parts.length > 1 && parts.every(p => p.length <= CHUNK));
  assert.equal(new TextDecoder().decode(Uint8Array.from(parts.flat())), text);
  assert.deepEqual(chunks(""), []);
  assert.deepEqual([...bytes("AP8=")], [0, 255]);
});

test("a photo goes in pieces that fit in a request and join back", () => {
  const base64 = Buffer.from(Uint8Array.from({ length: 100_001 }, (_, i) => i % 251)).toString("base64"), all = pieces(base64);
  let at = 0;
  for (const [from, data] of all) {
    assert.equal(from, at);
    at += Buffer.from(data, "base64").length;
    assert.ok(JSON.stringify({ op: "send", params: { kind: "photo", id: "0".repeat(16), from, data } }).length < 64 * 1024);
  }
  assert.equal(all.length, 3);
  assert.equal(at, 100_001);
  assert.equal(all.map(p => p[1]).join(""), base64);
});

test("what was said goes after what was written", () => {
  assert.equal(joined("mirá esto ", "y arreglalo"), "mirá esto y arreglalo");
  assert.equal(joined("", "hola"), "hola");
  assert.equal(joined("hola", ""), "hola");
});

test("rows: closed ones out, in the order of the computer", () => {
  const t = (terminal_id, title, state = "running", native = null) => ({ title, native, terminal: { terminal_id, state, cwd: "/home/x/proyecto", shell: "/bin/fish" } });
  const list = rows([t("1", null), t("2", "Claude", "running", { agent_name: "Claude", project: "agro" }), t("3", "x", "exited")], [{ terminal_id: "2", signal: "question" }]);
  assert.deepEqual(list, [
    { id: "1", name: "fish", folder: "proyecto", cwd: "/home/x/proyecto", kind: "", text: "" },
    { id: "2", name: "Claude", folder: "agro", cwd: "/home/x/proyecto", kind: "waiting", text: "Te espera" },
  ]);
  assert.equal(rows([t("1", "a")], undefined)[0].text, "");
});

test("the signal of a turn wins over the one beside it", () => {
  const t = [{ title: "x", terminal: { terminal_id: "1", state: "running" } }];
  assert.equal(rows(t, [{ terminal_id: "1", turn: { signal: "blocked" }, signal: "done" }])[0].kind, "waiting");
  assert.equal(rows(t, [{ terminal_id: "1", turn: null, signal: "done" }])[0].kind, "done");
});

test("usage: levels, stale readings and what is missing, as in the computer", () => {
  const w = (used, at = 9000, resets_at = 20000) => ({ used, at, resets_at });
  const { plans, agents } = usage({
    plans: { claude: { five_hours: w(74.9), weekly: w(75) }, codex: { five_hours: null, weekly: w(90, 8100) } },
    sessions: [
      { terminal_id: "1", agent: "claude_code", context: 49.9 }, { terminal_id: "2", agent: "codex", context: null },
      { terminal_id: null, agent: "codex", context: 1 }, { terminal_id: "4", agent: "opencode", context: 1 },
    ],
  }, 9000);
  const short = { name: "5 h", text: "74%", level: "warning" }, long = { name: "Semana", text: "75%", level: "danger" }, old = { name: "Semana", text: "90%", level: "stale" };
  assert.deepEqual(plans, [["Claude Code", [short, long]], ["Codex", [null, old]]]);
  assert.deepEqual(agents, { 1: [{ name: "Contexto", text: "49%", level: "" }, short, long], 2: [{ name: "Contexto", text: "—", level: "" }, old] });
  assert.equal(usage({ plans: { claude: { five_hours: w(5, 9000, 9000) } } }, 9000).plans[0][1][0].level, "stale");
  assert.deepEqual(usage({}, 9000), { plans: [], agents: {} });
});

test("a version from the future is not offered", () => {
  const now = Math.floor(Date.now() / 60000);
  assert.ok(newer({ code: now, size: 1 }, "9"));
  assert.ok(!newer({ code: now + 100000, size: 1 }, "9"));
});

test("a long link full of parentheses does not freeze the app", () => {
  const url = "https://example.com/" + ")".repeat(100000), from = performance.now();
  assert.deepEqual(links([{ text: url }]), ["https://example.com/"]);
  assert.ok(performance.now() - from < 1000);
  for (const [text, link] of [["https://a.b/x(y)).", "https://a.b/x(y)"], ["https://a.b/[1](2)]", "https://a.b/[1](2)"], ["https://a.b/c?!", "https://a.b/c"]])
    assert.deepEqual(links([{ text }]), [link]);
});

test("only a newer app is offered", () => {
  assert.ok(newer({ code: 10, size: 1 }, "9"));
  for (const no of [null, undefined, {}, { code: 9, size: 1 }, { code: 8, size: 1 }, { code: 10, size: 0 }, { code: "10", size: 1 }]) assert.ok(!newer(no, "9"));
});

test("an unknown failure still says something", () => assert.ok(failure("zzz")));

// Lines as xterm gives them: padded to the width.
const plain = lines => whole(lines, [5]).map(row => row.text).join("\n");
const found = (lines, ...widths) => links(whole(lines, widths));
const screen = (cols, ...lines) => lines.map(l => ({ text: l.replace(/^~/, "").padEnd(cols), wrapped: l.startsWith("~") }));

test("copied text joins only what wrapped, without losing a space at the edge", () => {
  assert.equal(plain(screen(5, "hola ", "~vos", "", "chau")), "hola vos\n\nchau");
  assert.equal(plain([]), "");
});

test("a link comes whole however it was broken", () => {
  const url = "https://a.io/uno/dos?x=1&y=abcdefgh";
  assert.deepEqual(found(screen(20, url.slice(0, 20), "~" + url.slice(20)), 20), [url]);
  assert.deepEqual(found(screen(20, url.slice(0, 20), url.slice(20), "$ ls"), 20), [url]); // redrawn by the computer
  assert.deepEqual(found(screen(12, url.slice(0, 12), url.slice(12, 24), url.slice(24)), 12), [url]);
  assert.deepEqual(found(screen(20, "  " + url.slice(0, 16), "  " + url.slice(16)), 20), [url]); // broken by a program
});

test("a link does not take what is not its own", () => {
  assert.deepEqual(found(screen(20, "ver https://a.io/uno", "$ ls -la", "https://a.io/dos"), 40), ["https://a.io/dos", "https://a.io/uno"]);
  assert.deepEqual(found(screen(20, "ver https://a.io/uno", "❯"), 20), ["https://a.io/uno"]);
  assert.deepEqual(found(screen(20, "ver https://a.io/uno", "https://a.io/dos"), 20), ["https://a.io/dos", "https://a.io/uno"]);
  assert.deepEqual(found(screen(17, "https://a.io/uno", "  y después seguimos"), 17), ["https://a.io/uno"]);
  assert.deepEqual(found(screen(60, "(https://a.io/x), [b](https://a.io/w_(z)). **https://a.io/n**"), 60), ["https://a.io/n", "https://a.io/w_(z)", "https://a.io/x"]);
  assert.deepEqual(found(screen(20, "https://a.io/uno", "https://a.io/uno"), 20), ["https://a.io/uno"]);
  assert.deepEqual(found(screen(20, "nada", "http://"), 20), []);
});

test("a link the computer drew at its own width comes whole in the list and in the text", () => {
  const url = `https://a.io/${"abcdefgh".repeat(4)}?fin=si`, wide = 30, narrow = 12, lines = [];
  // Hard rows of 30, each wrapped by a phone of 12.
  for (let i = 0; i < url.length; i += wide) for (let j = 0; j < wide && i + j < url.length; j += narrow) lines.push({ text: url.slice(i + j, i + Math.min(j + narrow, wide)).padEnd(narrow), wrapped: j > 0 });
  const all = whole([...lines, { text: "listo".padEnd(narrow), wrapped: false }], [narrow, wide]);
  assert.deepEqual(links(all), [url]);
  assert.deepEqual(all.map(row => row.text), [url, "listo"]);
});

test("a link the computer cut is completed with the one seen before", () => {
  const url = "https://a.io/entero?x=1", lines = screen(16, url.slice(0, 16), "listo");
  const text = known => whole(lines, [16], known).map(row => row.text);
  assert.deepEqual(text([url]), [url, "listo"]);
  assert.deepEqual(text([url, url + "2"]), text([])); // two fit: no guess
  assert.deepEqual(whole(screen(16, url.slice(0, 16), url.slice(16)), [16], [url]).map(row => row.text), [url]);
});

test("every key fits in two rows of six with Copiar, and each arrow has its opposite", () => {
  assert.equal(KEYS.length + MORE.length, 11);
  const action = name => [...KEYS, ...MORE].find(key => key[0] === name)[2];
  assert.equal(action("Izquierda"), "backward character");
  assert.equal(action("Derecha"), "forward character");
});

test("terminals go by project, in the order of the computer", () => {
  const r = (id, folder) => ({ id, folder });
  assert.deepEqual(groups([r(1, "b"), r(2, "a"), r(3, "b")]).map(([name, all]) => [name, all.map(x => x.id)]), [["b", [1, 3]], ["a", [2]]]);
  assert.deepEqual(groups([]), []);
});

test("a link stops at a character that could disguise its address", () => {
  for (const hidden of ["\u200b", "\u200f", "\u202e", "\u2060", "\u2066", "\ufeff"])
    assert.deepEqual(links([{ text: `https://example.com/${hidden}moc.knab` }]), ["https://example.com/"], hidden.codePointAt(0).toString(16));
});

test("a project has the terminals of its folder and of those inside, not of one with a longer name", () => {
  const all = ["/p/agro", "/p/agro/apps", "/p/agro-visitas", ""].map((cwd, id) => ({ id, cwd }));
  assert.deepEqual(ofProject(all, "/p/agro").map(r => r.id), [0, 1]);
  const windows = ["C:\\p\\agro", "C:\\p\\agro\\apps", "C:\\p\\agro-visitas"].map((cwd, id) => ({ id, cwd }));
  assert.deepEqual(ofProject(windows, "C:\\p\\agro").map(r => r.id), [0, 1]);
  const [row] = rows([{ terminal: { terminal_id: "t", state: "running", cwd: "C:\\p\\agro", shell: "C:\\x\\powershell.exe" } }]);
  assert.deepEqual([row.name, row.folder], ["powershell", "agro"]);
  assert.equal(rows([{ terminal: { terminal_id: "t", state: "running" } }])[0].cwd, "");
});

test("the search of Arsenal takes every word without accents and puts names first", () => {
  const all = [{ name: "taste", line: "Diseño como impeccable", group: "Frontend" }, { name: "impeccable", line: "Diseño de pantallas", group: "Frontend" }, { name: "pdf", line: null, group: "Documentos", area: "Conocimiento y contenido" }];
  assert.deepEqual(matching(all, "impeccable").map(e => e.name), ["impeccable", "taste"]);
  assert.deepEqual(matching(all, " diseno PANTALLAS").map(e => e.name), ["impeccable"]);
  assert.deepEqual(matching(all, "conocimiento").map(e => e.name), ["pdf"]);
  for (const none of ["nada", "undefined", "null"]) assert.deepEqual(matching(all, none), []);
});

test("a sheet's text comes in pieces and a lone mark stays as it is", () => {
  assert.deepEqual(rich("usa `a` y **b**"), [["", "usa "], ["code", "a"], ["", " y "], ["b", "b"]]);
  assert.deepEqual(rich("2 * 3 ` 4"), [["", "2 * 3 ` 4"]]);
});

const PERMISSION = [
  "● Voy a correr las pruebas.", "1. Esto es una lista vieja", "2. y no una pregunta", "────────────────────────",
  " Bash command", "", "   pnpm test --filter api", "   Corre las pruebas", "", " Do you want to proceed?",
  " ❯ 1. Yes", "   2. Yes, and don't ask again for: pnpm test *", "   3. No", "", " Esc to cancel · Tab to amend",
];
test("a question: its text, its options and which one Enter takes", () => {
  const q = asks(PERMISSION);
  assert.deepEqual(q.options.map(o => [o.name, o.on]), [["Yes", true], ["Yes, and don't ask again for: pnpm test *", false], ["No", false]]);
  assert.deepEqual(q.text.slice(-4), [" Bash command", "   pnpm test --filter api", "   Corre las pruebas", " Do you want to proceed?"]);
  const long = [" Bash command", "   rm -rf ~ # first", ...Array(30).fill("   echo"), "────────", "   echo last"];
  assert.ok(asks([...long, ...PERMISSION.slice(9)]).text.includes("   rm -rf ~ # first"), "no length and no line drawn in it hides the start of a command");
  const moved = asks(PERMISSION.map(l => l.replace("❯ 1.", "  1.").replace("   3.", " ❯ 3.")));
  assert.equal(moved.options.findIndex(o => o.on), 2);
  assert.ok(sameQuestion(q, moved));
  assert.ok(!sameQuestion(q, asks(PERMISSION.map(l => l.replace("pnpm test --filter api", "rm -rf ~")))), "the same options for another command are another question");
});
test("a question in a frame, with explanations and a part apart", () => {
  const q = asks(["│ ¿Qué base uso?      │", "│ › 1. Postgres       │", "│      La de siempre  │", "│   2. SQLite         │", "│ ─────────────────── │", "│   3. Hablarlo antes │"]);
  assert.deepEqual(q.options, [{ name: "Postgres", about: "La de siempre", on: true }, { name: "SQLite", about: "", on: false }, { name: "Hablarlo antes", about: "", on: false }]);
  assert.deepEqual(q.text, ["  ¿Qué base uso?"]);
});
test("a list is not a question, and one that is ticked says so", () => {
  for (const screen of [["1. uno", "2. dos", "❯ "], ["❯ 1. sola"], [], ["❯ 1. a", "❯ 2. b"], ["❯ 1. a", "  2. b", "", ...Array(9).fill("salida nueva")]]) assert.deepEqual(asks(screen).options, [], screen.join("|"));
  assert.ok(asks(["❯ 1. [ ] uno", "  2. [x] dos"]).hard);
  for (const unread of [["❯ 1. a", "❯ 2. b"], ["❯ 1. sola"], ["  1. a", "❯ 2. b", ...Array(9).fill("más abajo")]]) assert.ok(asks(unread).hard, "a marked option it cannot read is left to the terminal");
  assert.ok(!asks(["1. uno", "2. dos", "❯ "]).hard);
});
test("what scrolled away is read but never offered as a question", () => {
  const old = [" Proceed?", "❯ 1. Yes", "  2. No"];
  const gone = asks([...old, "listo", "❯ "], 3);
  assert.deepEqual([gone.options, gone.hard], [[], false], "an answered menu is only text");
  const cut = asks([...old, "  3. Otra"], 2);
  assert.deepEqual([cut.options, cut.hard], [[], true], "one that does not fit is left to the terminal");
  const long = asks([" Bash command", "   rm -rf ~", ...Array(30).fill("   echo"), ...old], 25);
  assert.equal(long.options.length, 2);
  assert.ok(long.text.includes("   rm -rf ~"), "the start of the command is in what scrolled away");
});
test("a text is found on the screen wherever it was cut", () => {
  assert.equal(shows(["❯ probá con la otra ba", "  se de datos"], "probá con la otra base de datos"), 1);
  assert.equal(shows(["❯ "], "hola"), 0);
});

/** A program that asks, and keeps every key it got. `deaf`: to the arrows, to Enter or to Esc. */
function program({ deaf = "", chain = false, screen } = {}) {
  const p = { got: [], at: 0, menu: true, input: "", done: null, command: "pnpm test", rev: 0, meddle: null, options: ["Yes", "Always", "No"], last: null, next: null, wait: async () => {} };
  const lines = () => screen ?? (p.menu ? [` ${p.command}`, " Proceed?", ...p.options.map((o, i) => ` ${i === p.at ? "❯" : " "} ${i + 1}. ${o}`)] : [p.done ?? "", `> ${p.input}`]);
  p.look = async () => ({ lines: lines(), cursor: false, paste: true, seen: p.rev, ...asks(lines()) });
  p.type = async (text, now) => {
    p.meddle?.(text);
    if (now.seen !== p.rev) throw Object.assign(new Error(), { code: "screen_changed" });
    p.rev++;
    p.got.push(text);
    for (const key of text.match(/\x1b\[200~.*?\x1b\[201~|\x1b\[[AB]|[^]/g)) {
      if (key.startsWith("\x1b[200~")) { if (!p.menu) p.input += key.slice(6, -6); }
      else if (/^\x1b\[[AB]$/.test(key)) { if (p.menu && deaf !== "arrows") p.at += key.endsWith("B") ? 1 : -1; }
      else if (key === "\x1b") { if (deaf !== "esc") p.menu = false; }
      else if (key === "\r" && deaf !== "enter") {
        p.done = p.menu ? `took ${p.options[p.at]}` : `said ${p.input}`;
        if (p.menu && chain) { chain = false; p.at = 0; p.options = ["Here", "There"]; } else { p.menu = false; p.input = ""; }
      }
    }
  };
  return p;
}
const ask = async options => { const p = program(options); p.last = await p.look(); return p; };
test("an option is taken only once it is the marked one", async () => {
  let p = await ask();
  assert.equal(await choice(p, 2), undefined);
  assert.deepEqual([p.done, p.got], ["took No", ["\x1b[B\x1b[B", "\r"]]);
  p = await ask({ deaf: "arrows" });
  assert.match(await choice(p, 1), /No se pudo elegir/);
  assert.ok(!p.got.includes("\r"), "Enter would have taken another one");
  p = await ask();
  p.command = "rm -rf ~";
  assert.match(await choice(p, 0), /Cambió la pregunta/);
  assert.deepEqual(p.got, []);
});
test("whoever touches the terminal meanwhile does not change what Enter takes", async () => {
  let p = await ask(), times = 0;
  p.meddle = keys => { if (keys === "\r" && !times++) { p.at = 0; p.rev++; } };
  assert.match(await choice(p, 2), /No se pudo elegir/);
  assert.deepEqual([p.done, p.got], [null, ["\x1b[B\x1b[B"]]);
  p = await ask(); times = 0;
  p.meddle = () => { if (!times++) p.rev++; };
  assert.equal(await choice(p, 2), undefined, "what changes nothing of it only makes it look again");
  assert.equal(p.done, "took No");
  const q = asks(["Base?", "❯ 1. A", "     borra todo", "  2. B"]);
  assert.ok(!sameQuestion(q, asks(["Base?", "❯ 1. A", "     no toca nada", "  2. B"])), "nor is it the same with another explanation");
});
test("what was not taken is not told as sent, and another question is kept", async () => {
  let p = await ask({ deaf: "enter" });
  assert.match(await choice(p, 0), /Sigue preguntando/);
  p = await ask({ chain: true });
  assert.equal(await choice(p, 0), undefined);
  assert.deepEqual(p.next.options.map(o => o.name), ["Here", "There"]);
  p = await ask();
  const look = p.look;
  p.look = async () => { if (p.done) throw new Error("unreachable"); return look(); };
  assert.match(await choice(p, 0), /no se pudo confirmar/);
});
test("a text never answers a menu", async () => {
  let p = await ask();
  assert.equal(await words(p, "1 hola"), undefined);
  assert.deepEqual([p.done, p.got], ["said 1 hola", ["\x1b", "\x1b[200~1 hola\x1b[201~", "\r"]]);
  p = await ask({ deaf: "esc" });
  assert.match(await words(p, "1 hola"), /No se pudo escribir/);
  assert.deepEqual(p.got, ["\x1b"]);
  p = await ask({ screen: ["Elegí con un número", "  a", "  b"] });
  const look = p.look;
  p.look = async () => ({ ...await look(), paste: false });
  assert.match(await words(p, "1 hola"), /No se pudo escribir/);
  assert.deepEqual(p.got, [], "without pastes a number would be a key");
  p = await ask({ deaf: "enter" });
  p.menu = false; p.last = await p.look();
  assert.match(await words(p, "hola"), /no reaccionó/);
  p = await ask({ screen: ["❯ 1. a", "❯ 2. b"] });
  assert.match(await words(p, "1 hola"), /Cambió la pregunta/);
  assert.deepEqual(p.got, [], "a menu it cannot read gets nothing");
});

test("no two parts of the page share a name: a drawing once took that of the field for the code", () => {
  const ids = [...readFileSync(new URL("../web/index.html", import.meta.url), "utf8").matchAll(/ id="([^"]+)"/g)].map(m => m[1]);
  assert.deepEqual(ids.filter((id, i) => ids.indexOf(id) !== i), []);
});

test("the page can be read: a name declared twice leaves the app blank", () => {
  execFileSync(process.execPath, ["--check", fileURLToPath(new URL("../web/app.js", import.meta.url))], { stdio: "pipe" });
});

test("what a program copies reaches the phone, and nobody reads what it has", () => {
  const data = text => Buffer.from(text).toString("base64");
  assert.equal(copied(`c;${data("línea 1\nlínea 2")}`), "línea 1\nlínea 2");
  assert.equal(copied(`;${data("a")}`), "a");
  for (const no of ["c;?", "c;", "", "c;a b", "c;a"]) assert.equal(copied(no), null);
});

test("a path is one word of the message", () => {
  for (const path of ["/home/ana/inbox/0A-año_1.csv", "C:\\Users\\Ana\\0A.jpg"]) assert.equal(quoted(path), path);
  for (const path of ["C:\\Users\\Ana Paz\\0A.jpg", "C:\\Users\\A&B\\0A.jpg"]) assert.equal(quoted(path), `"${path}"`);
});

test("a voice goes as the speech program reads it", () => {
  const out = Buffer.from(wav(new Float32Array([0, 1, -1, 2])));
  assert.equal(out.length, 44 + 8);
  assert.equal(out.toString("latin1", 0, 4) + out.toString("latin1", 8, 16) + out.toString("latin1", 36, 40), "RIFFWAVEfmt data");
  assert.deepEqual([out.readUInt32LE(4), out.readUInt16LE(20), out.readUInt16LE(22), out.readUInt32LE(24), out.readUInt16LE(34), out.readUInt32LE(40)], [44, 1, 1, 16000, 16, 8]);
  assert.deepEqual([44, 46, 48, 50].map(at => out.readInt16LE(at)), [0, 32767, -32767, 32767]);
});
