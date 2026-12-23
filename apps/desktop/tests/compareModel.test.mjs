// Unit tests of the schema comparison's pure logic (src/schema/compareModel.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  changeCounts,
  countDrops,
  defaultSelection,
  dropsObjects,
  groupChanges,
  hasDifferences,
  lineDiff,
  needsTypedConfirm,
  schemaConfirmed,
  selectedIds,
  setAll,
  tickState,
} from "../src/schema/compareModel.ts";

const ch = (kind, name, change, over = {}) => ({ id: `${kind}:${name}`, kind, name, parent: null, change, source: null, target: null, statements: [], warnings: [], ...over });
const CHANGES = [
  ch("trigger", "trg", "new", { parent: "orders", id: "trigger:orders.trg" }),
  ch("view", "v_b", "changed"),
  ch("table", "orders", "changed"),
  ch("table", "old_t", "gone"),
  ch("table", "a_new", "new"),
  ch("view", "v_a", "new"),
];

test("groups by kind in a fixed order, sorted by name, empty groups left out", () => {
  const groups = groupChanges(CHANGES);
  assert.deepEqual(groups.map((g) => g.kind), ["table", "view", "trigger"]);
  assert.deepEqual(groups[0].items.map((c) => c.name), ["a_new", "old_t", "orders"]);
  assert.deepEqual(groups[1].items.map((c) => c.name), ["v_a", "v_b"]);
});

test("the filter matches the name, the table of a trigger and the kind", () => {
  assert.deepEqual(groupChanges(CHANGES, "ORD").flatMap((g) => g.items.map((c) => c.name)), ["orders", "trg"]);
  assert.deepEqual(groupChanges(CHANGES, "view").map((g) => g.kind), ["view"]);
  assert.deepEqual(groupChanges(CHANGES, "nothing"), []);
  assert.equal(groupChanges(CHANGES, "  ").length, 3);
});

test("new and changed start ticked, what exists only in the target does not", () => {
  const sel = defaultSelection(CHANGES);
  assert.equal(sel.size, 5);
  assert.ok(!sel.has("table:old_t"));
});

test("selected ids follow the order of the result and skip stale ids", () => {
  const sel = new Set(["view:v_a", "table:orders", "table:gone_since"]);
  assert.deepEqual(selectedIds(CHANGES, sel), ["table:orders", "view:v_a"]);
});

test("select all and none of a group", () => {
  const tables = CHANGES.filter((c) => c.kind === "table");
  const none = setAll(new Set(), tables, false);
  assert.equal(tickState(none, tables), "none");
  const all = setAll(none, tables, true);
  assert.equal(tickState(all, tables), "all");
  all.delete("table:old_t");
  assert.equal(tickState(all, tables), "some");
  assert.equal(setAll(all, tables, false).size, 0);
});

test("drops are counted by statement, a dropped default or NOT NULL is not one", () => {
  assert.equal(countDrops(["DROP TABLE t", "ALTER TABLE t DROP COLUMN c", "ALTER TABLE t ALTER COLUMN c DROP NOT NULL", "ALTER TABLE t ALTER c DROP DEFAULT", "CREATE TABLE x (a int)"]), 2);
  assert.equal(countDrops([]), 0);
});

test("a ticked object only in the target drops something", () => {
  assert.ok(!dropsObjects(CHANGES, defaultSelection(CHANGES)));
  assert.ok(dropsObjects(CHANGES, new Set(["table:old_t"])));
});

test("typing the schema is asked for drops and on production, and must match exactly", () => {
  assert.ok(!needsTypedConfirm(["CREATE TABLE t (a int)"], false));
  assert.ok(needsTypedConfirm(["DROP VIEW v"], false));
  assert.ok(needsTypedConfirm(["CREATE TABLE t (a int)"], true));
  assert.ok(schemaConfirmed("dst", "dst"));
  assert.ok(!schemaConfirmed("DST", "dst"));
  assert.ok(!schemaConfirmed("", ""));
});

test("counts of each kind of change", () => {
  assert.deepEqual(changeCounts(CHANGES), { new: 3, changed: 2, gone: 1 });
});

test("line diff: equal text has no differences", () => {
  const rows = lineDiff("a\nb\nc", "a\nb  \nc\n");
  assert.ok(!hasDifferences(rows));
  assert.equal(rows.length, 3);
});

test("line diff: a changed line sits side by side, an added line faces a gap", () => {
  const rows = lineDiff("CREATE VIEW v AS\nSELECT 1\nFROM t", "CREATE VIEW v AS\nSELECT 2\nFROM t\nWHERE x");
  assert.deepEqual(rows.map((r) => r.kind), ["same", "mod", "same", "add"]);
  assert.deepEqual(rows[1], { left: "SELECT 1", right: "SELECT 2", kind: "mod" });
  assert.deepEqual(rows[3], { left: null, right: "WHERE x", kind: "add" });
});

test("line diff: a definition on one side only", () => {
  assert.deepEqual(lineDiff("a\nb", null).map((r) => r.kind), ["del", "del"]);
  assert.deepEqual(lineDiff(null, "a").map((r) => [r.left, r.right]), [[null, "a"]]);
  assert.deepEqual(lineDiff(null, null), []);
});

test("line diff: CRLF and a final newline are not differences, removed lines keep their place", () => {
  assert.ok(!hasDifferences(lineDiff("a\r\nb\r\n", "a\nb")));
  const rows = lineDiff("a\nx\nb", "a\nb");
  assert.deepEqual(rows.map((r) => r.kind), ["same", "del", "same"]);
});
