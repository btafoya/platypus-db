// Unit tests of the data synchronization helpers (src/schema/dataSyncModel.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CONFIRM_WORD,
  changesOf,
  choicesProblem,
  compareOptions,
  confirmed,
  countStatements,
  defaultTicked,
  emptyChoices,
  failedNumber,
  needsMapping,
  needsTypedConfirmation,
  setAllTicked,
  suggestMapping,
  tableResults,
  targetOf,
  tickedTables,
  toggled,
  totals,
  verbOf,
} from "../src/schema/dataSyncModel.ts";

const summary = (source, over = {}) => ({ source, target: source, same: 0, added: 0, removed: 0, changed: 0, skipped: null, only_in: null, ...over });

test("a mapping is needed when the target names columns differently", () => {
  assert.equal(needsMapping(["id", "name"], ["name", "id", "extra"]), false);
  assert.equal(needsMapping(["id", "full_name"], ["id", "name"]), true);
});

test("suggestMapping pairs columns that read the same apart from case and punctuation", () => {
  const mapping = suggestMapping(["id", "userId", "createdAt", "note"], ["id", "USER_ID", "created_at", "other"]);
  assert.deepEqual(mapping, { userId: "USER_ID", createdAt: "created_at" });
});


test("targetOf is the mapped column, else the namesake, else none", () => {
  const target = ["id", "title"];
  assert.equal(targetOf("name", { name: "title" }, target), "title");
  assert.equal(targetOf("id", {}, target), "id");
  assert.equal(targetOf("note", {}, target), "");
  assert.equal(targetOf("id", { id: "" }, target), "");
});

test("compareOptions keeps only the mapping that renames and the key that was chosen", () => {
  const choices = { ...emptyChoices(), filter: "  id > 3 ", mapping: { name: "title", id: "id", note: "", gone: "x" }, key: ["code"], exclude: ["note"], deleteMissing: true };
  assert.deepEqual(compareOptions(choices, ["id", "name", "note", "code"]), {
    filter: "id > 3",
    target_filter: "",
    delete_missing: true,
    key: ["code"],
    column_map: [["name", "title"]],
    exclude: ["note"],
  });
  assert.deepEqual(compareOptions(emptyChoices(), ["id"]), { filter: null, target_filter: null, delete_missing: false, key: null, column_map: null, exclude: [] });
});

test("choicesProblem finds the choices a comparison would refuse", () => {
  const source = ["id", "a", "b"];
  const target = ["id", "a", "b", "c"];
  const choices = (over) => ({ ...emptyChoices(), ...over });
  assert.equal(choicesProblem(choices({}), source, target), null);
  assert.equal(choicesProblem(choices({ key: ["a"], exclude: ["a"] }), source, target), "key:a");
  assert.equal(choicesProblem(choices({ mapping: { a: "b" } }), source, target), "twice:b");
  assert.equal(choicesProblem(choices({ mapping: { a: "zzz" } }), source, target), "missing:zzz");
  assert.equal(choicesProblem(choices({ key: ["a"], mapping: { a: "" } }), source, target), "nokey:a");
  // A column left out may go nowhere.
  assert.equal(choicesProblem(choices({ exclude: ["a"], mapping: { a: "" } }), source, target), null);
});

test("toggled adds and removes without repeating", () => {
  assert.deepEqual(toggled(["a"], "b", true), ["a", "b"]);
  assert.deepEqual(toggled(["a", "b"], "a", true), ["b", "a"]);
  assert.deepEqual(toggled(["a", "b"], "a", false), ["b"]);
});

test("statements are counted by what they do", () => {
  const statements = ["DELETE FROM t WHERE id = 1", "update t set a = 1", "INSERT INTO t VALUES (1)", "INSERT INTO t VALUES (2)", "SET IDENTITY_INSERT t ON"];
  assert.deepEqual(countStatements(statements), { insert: 2, update: 1, delete: 1, other: 1, total: 5 });
  assert.equal(verbOf("  \n delete from x"), "delete");
  assert.equal(verbOf(""), "other");
});

test("deleting rows needs the word typed", () => {
  const some = countStatements(["DELETE FROM t WHERE id = 1"]);
  assert.equal(needsTypedConfirmation(some), true);
  assert.equal(confirmed(some, ""), false);
  assert.equal(confirmed(some, "delete"), false);
  assert.equal(confirmed(some, ` ${CONFIRM_WORD} `), true);
  const safe = countStatements(["INSERT INTO t VALUES (1)"]);
  assert.equal(confirmed(safe, ""), true);
});

test("the number of the failed statement is read from the error", () => {
  assert.equal(failedNumber("Statement 12 of 40 failed (INSERT INTO t): duplicate key"), 12);
  assert.equal(failedNumber("connection lost"), null);
});

test("only compared tables that differ are ticked at first", () => {
  const list = [
    summary("same", { same: 3 }),
    summary("diff", { added: 1 }),
    summary("gone_rows", { removed: 2 }),
    summary("big", { skipped: "over 500,000 rows", added: 9 }),
    summary("only_source", { target: null, skipped: "only in source", only_in: "source" }),
  ];
  assert.deepEqual([...defaultTicked(list, false)], ["diff"]);
  assert.deepEqual([...defaultTicked(list, true)], ["diff", "gone_rows"]);
  assert.equal(changesOf(list[3], true), 0);
});

test("ticking all leaves skipped tables out and keeps the foreign key order", () => {
  const list = [summary("parent", { added: 1 }), summary("skipped", { skipped: "x" }), summary("child", { changed: 1 })];
  assert.deepEqual(tickedTables(list, setAllTicked(list, true)), ["parent", "child"]);
  assert.deepEqual(tickedTables(list, new Set(["child", "skipped"])), ["child"]);
  assert.deepEqual([...setAllTicked(list, false)], []);
});

test("totals add up the ticked tables and count the skipped ones", () => {
  const list = [summary("a", { same: 1, added: 2, changed: 3, removed: 4 }), summary("b", { same: 10, added: 1 }), summary("c", { skipped: "x" })];
  assert.deepEqual(totals(list, new Set(["a", "c"])), { tables: 1, same: 1, added: 2, changed: 3, removed: 4, skipped: 1 });
});

test("table results: all applied, or the failing table named and the rest rolled back", () => {
  const tables = ["parent", "child", "empty"];
  const owners = [1, 0, 0, 1];
  const counts = [2, 2, 0];
  assert.deepEqual(
    tableResults(tables, owners, counts, "ok").map((r) => r.outcome),
    ["applied", "applied", "nothing"],
  );
  assert.deepEqual(
    tableResults(tables, owners, counts, 1).map((r) => r.outcome),
    ["rolled_back", "failed", "nothing"],
  );
  assert.deepEqual(
    tableResults(tables, owners, counts, 2).map((r) => r.outcome),
    ["failed", "rolled_back", "nothing"],
  );
});

test("a column matched with (none) is sent in exclude, so the backend does not match it by name", () => {
  const choices = { ...emptyChoices(), mapping: { name: "", note: "" }, exclude: ["note"] };
  const options = compareOptions(choices, ["id", "name", "note"]);
  assert.deepEqual(options.exclude, ["note", "name"]);
  assert.equal(options.column_map, null);
});

test("the target gets a filter of its own only when the mapping renames columns", () => {
  const renamed = { ...emptyChoices(), filter: "a > 1", targetFilter: " b > 1 ", mapping: { a: "b" } };
  const options = compareOptions(renamed, ["a"]);
  assert.equal(options.filter, "a > 1");
  assert.equal(options.target_filter, "b > 1");
  assert.equal(compareOptions({ ...emptyChoices(), filter: "a > 1", targetFilter: "zzz" }, ["a"]).target_filter, null);
});
