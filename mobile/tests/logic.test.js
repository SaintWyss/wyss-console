import { test } from "node:test";
import assert from "node:assert/strict";
import { CHUNK, bytes, chunks, control, failure, keyBytes, newer, pasted, rows } from "../web/logic.js";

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

test("rows: closed ones out, who waits first", () => {
  const t = (terminal_id, title, state = "running", native = null) => ({ title, native, terminal: { terminal_id, state, cwd: "/home/x/proyecto", shell: "/bin/fish" } });
  const list = rows([t("1", null), t("2", "Claude", "running", { agent_name: "Claude", project: "agro" }), t("3", "x", "exited")], [{ terminal_id: "2", signal: "question" }]);
  assert.deepEqual(list, [
    { id: "2", name: "Claude", folder: "agro", kind: "waiting", text: "Te espera" },
    { id: "1", name: "fish", folder: "proyecto", kind: "", text: "" },
  ]);
  assert.equal(rows([t("1", "a")], undefined)[0].text, "");
});

test("the signal of a turn wins over the one beside it", () => {
  const t = [{ title: "x", terminal: { terminal_id: "1", state: "running" } }];
  assert.equal(rows(t, [{ terminal_id: "1", turn: { signal: "blocked" }, signal: "done" }])[0].kind, "waiting");
  assert.equal(rows(t, [{ terminal_id: "1", turn: null, signal: "done" }])[0].kind, "done");
});

test("only a newer app is offered", () => {
  assert.ok(newer({ code: 10, size: 1 }, "9"));
  for (const no of [null, undefined, {}, { code: 9, size: 1 }, { code: 8, size: 1 }, { code: 10, size: 0 }, { code: "10", size: 1 }]) assert.ok(!newer(no, "9"));
});

test("an unknown failure still says something", () => assert.ok(failure("zzz")));
