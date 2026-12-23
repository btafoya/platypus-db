// Unit tests of the saved comparison profiles' helpers (src/schema/compareProfilesModel.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { choicesOf, dataOf, nameProblem, pickerOrder, profilesFor, resolve, saved, schedulable, sideOf, startsFrom, unticked, withoutExcluded } from "../src/schema/compareProfilesModel.ts";

const profile = (over = {}) => ({
  id: "p1",
  name: "Nightly",
  kind: "schema",
  source: sideOf("a", null, "public"),
  target: sideOf("b", null, "staging"),
  output: "editor",
  excluded: [],
  data: null,
  ...over,
});

test("a side has a table only when one is given", () => {
  assert.deepEqual(sideOf("a", "db", "public"), { connection_id: "a", database: "db", schema: "public" });
  assert.deepEqual(sideOf("a", null, "public", "t"), { connection_id: "a", database: null, schema: "public", table: "t" });
});

test("the choices of a table comparison round-trip through a profile", () => {
  const choices = { filter: "id > 1", targetFilter: "ident > 1", deleteMissing: true, key: ["id"], mapping: { id: "ident" }, exclude: ["note"] };
  const data = dataOf(choices);
  assert.deepEqual(data, { filter: "id > 1", target_filter: "ident > 1", delete_missing: true, key: ["id"], mapping: { id: "ident" }, exclude: ["note"] });
  assert.deepEqual(choicesOf(data), choices);
  // A copy: editing the dialog's choices does not change the profile.
  data.key.push("x");
  assert.deepEqual(choices.key, ["id"]);
});

test("unticked lists what was taken out, in order; withoutExcluded keeps the same exclusions", () => {
  assert.deepEqual(unticked(["a", "b", "c"], new Set(["b"])), ["a", "c"]);
  assert.deepEqual(unticked([], new Set(["b"])), []);
  const ticked = withoutExcluded(new Set(["a", "b", "c"]), ["b", "gone-since"]);
  assert.deepEqual([...ticked], ["a", "c"]);
  // A difference the profile never saw is ticked as without a profile.
  assert.ok(withoutExcluded(new Set(["new"]), ["b"]).has("new"));
});

test("a profile starts from the schema (and table) it was saved on", () => {
  const p = profile();
  assert.ok(startsFrom(p, sideOf("a", null, "public")));
  assert.ok(!startsFrom(p, sideOf("a", null, "other")));
  assert.ok(!startsFrom(p, sideOf("c", null, "public")));
  assert.ok(!startsFrom(p, sideOf("a", "db", "public")));
  const t = profile({ kind: "table_data", source: sideOf("a", null, "public", "t") });
  assert.ok(startsFrom(t, sideOf("a", null, "public", "t")));
  assert.ok(!startsFrom(t, sideOf("a", null, "public", "u")));
  assert.ok(!startsFrom(t, sideOf("a", null, "public")));
});

test("profilesFor offers the kind and source of the dialog, by name", () => {
  const all = [
    profile({ id: "1", name: "b" }),
    profile({ id: "2", name: "a" }),
    profile({ id: "3", name: "data", kind: "schema_data" }),
    profile({ id: "4", name: "other source", source: sideOf("z", null, "public") }),
  ];
  assert.deepEqual(profilesFor(all, "schema", sideOf("a", null, "public")).map((p) => p.id), ["2", "1"]);
  assert.deepEqual(profilesFor(all, "schema_data", sideOf("a", null, "public")).map((p) => p.id), ["3"]);
});

test("resolve finds both connections, or the id of the deleted one", () => {
  const conns = [{ id: "a" }, { id: "b" }];
  const found = resolve(profile(), conns);
  assert.equal(found.source.id, "a");
  assert.equal(found.target.id, "b");
  assert.deepEqual(resolve(profile(), [{ id: "b" }]), { missing: "a" });
  assert.deepEqual(resolve(profile(), [{ id: "a" }]), { missing: "b" });
});

test("pickerOrder puts the profiles that cannot run last", () => {
  const all = [profile({ id: "1", name: "a", target: sideOf("gone", null, "s") }), profile({ id: "2", name: "z" }), profile({ id: "3", name: "m" })];
  assert.deepEqual(pickerOrder(all, [{ id: "a" }, { id: "b" }]).map((p) => p.id), ["3", "2", "1"]);
});

test("nameProblem refuses empty names and another profile's name, but not the profile's own", () => {
  const all = [profile({ id: "1", name: "Nightly" })];
  assert.equal(nameProblem("  ", all, null), "empty");
  assert.equal(nameProblem("nightly", all, null), "taken");
  assert.equal(nameProblem(" NIGHTLY ", all, "2"), "taken");
  assert.equal(nameProblem("Nightly", all, "1"), null);
  assert.equal(nameProblem("Weekly", all, null), null);
});

test("only a comparison of schemas can be scheduled", () => {
  assert.ok(schedulable(profile()));
  assert.ok(!schedulable(profile({ kind: "table_data" })));
  assert.ok(!schedulable(profile({ kind: "schema_data" })));
});

test("a saved profile keeps the rename detection it was saved with, and an old one has it off", () => {
  const { id, name, ...parts } = profile({ detect_renames: true });
  assert.equal(saved(null, " renames ", parts, "new").detect_renames, true);
  assert.equal(saved(null, "plain", { ...parts, detect_renames: undefined }, "new").detect_renames ?? false, false);
});
