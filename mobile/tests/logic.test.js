import { test } from "node:test";
import assert from "node:assert/strict";
import { CHUNK, KEYS, bytes, chunks, control, failure, groups, keyBytes, links, newer, pasted, rows, usage, whole, matching, ofProject, rich } from "../web/logic.js";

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
  assert.equal(KEYS.length, 11);
  const action = name => KEYS.find(key => key[0] === name)[2];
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
