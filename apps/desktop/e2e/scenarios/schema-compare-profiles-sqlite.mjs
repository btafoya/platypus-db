// Group W. Saved comparison profiles on the schema compare dialog, and the scheduled comparison.
// A comparison is saved with a view unticked; the next run from the picker ("Run") lists the
// same differences with the view still unticked, and its script leaves the view out; an empty
// or taken name cannot be saved; the profile cannot name a deleted connection (the backend says
// so); deleting it is asked of the backend and takes the picker away; a scheduled comparison of
// the profile fails with the differences while they exist and is "no differences" once the
// target is like the source (or the differences are unticked in the profile); a profile in use
// by a task cannot be deleted. SQLite only: two files.
// Not runnable on Linux (the E2E runner is Windows-only); written against the markup of
// src/schema/CompareProfileBar.tsx, CompareResult.tsx and CompareDialog.tsx.
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { ENGINES, PLACES, SRC, buttonIn, compareDialog, invoke, needsEngines, openPath, rowMenu, saveEngines } from "../schema-compare-helpers.mjs";

export const skip = needsEngines("sqlite");
const DST_NAME = "qa3s_dst";

export function setup({ dir }) {
  ENGINES.sqlite.seed(dir, SRC, `CREATE TABLE a (id INTEGER PRIMARY KEY, x TEXT); CREATE TABLE b (id INTEGER PRIMARY KEY); CREATE VIEW v AS SELECT id FROM b;`);
  ENGINES.sqlite.seed(dir, DST_NAME, `CREATE TABLE a (id INTEGER PRIMARY KEY);`);
  saveEngines(dir, ["sqlite"]);
}

const row = (id) => `${compareDialog}.querySelector('.compare-row[data-id="${id}"]')`;
const ticked = (id) => `${row(id)}.querySelector('input').checked`;
const preview = `(${compareDialog}.querySelector('.compare-preview')?.textContent ?? '')`;
const field = (name) => `${compareDialog}.querySelector('[data-field="${name}"]')`;

const setValue = (page, selector, value) =>
  page.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    const proto = el instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? 'change' : 'input', { bubbles: true }));
  })()`);

async function openDialog(page) {
  const p = PLACES.sqlite;
  await rowMenu(page, p.chain, p.last, "Compare with");
  await page.waitFor(`${compareDialog} !== null`);
}

/** Picks the target connection in the first select and waits for its schema. */
async function pickTarget(page, connection) {
  await page.eval(`(() => {
    const s = ${compareDialog}.querySelectorAll('select')[0];
    const o = [...s.options].find(o => o.textContent === ${JSON.stringify(connection)});
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(s, o.value);
    s.dispatchEvent(new Event('change', { bubbles: true }));
  })()`);
  await page.waitFor(`${compareDialog}.querySelectorAll('select')[1].value === 'main'`, 20_000);
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The newest run of the task `id`, or `null` while it has none. */
const lastRun = async (page, id) => {
  const r = await invoke(page, "list_schedules", {});
  return r.ok.find((s) => s.id === id)?.runs?.[0] ?? null;
};

export default async function (page, { dir }) {
  const p = PLACES.sqlite;
  await openPath(page, [...p.chain, p.last]);

  // With no profile saved there is no picker.
  await openDialog(page);
  assert.equal(await page.eval(`${compareDialog}.querySelector('[data-field="compare-profile"]')`), null);
  await pickTarget(page, "QA3 SQLite dst");
  await page.eval(`${buttonIn(compareDialog, "Compare")}.click()`);
  await page.waitFor(`${row("table:a")} !== null`, 30_000);

  // Untick the view, then save: an empty name is not accepted.
  await page.eval(`${row("view:v")}.querySelector('input').click()`);
  await page.waitFor(`${ticked("view:v")} === false`);
  await page.eval(`${field("save-profile")}.click()`);
  await page.waitFor(`${field("profile-name")} !== null`);
  assert.equal(await page.eval(`${field("profile-save")}.disabled`), true, "an empty name cannot be saved");
  await setValue(page, ".modal.schema-compare [data-field='profile-name']", "Drift");
  await page.waitFor(`${field("profile-save")}.disabled === false`);
  await page.eval(`${field("profile-save")}.click()`);
  await page.waitFor(`${field("profile-name")} === null && ${field("schedule-profile")} !== null`, 10_000);
  await page.eval(`${buttonIn(compareDialog, "Cancel")}.click()`);
  await page.waitFor(`${compareDialog} === null`);

  const listed = await invoke(page, "list_compare_profiles", {});
  assert.equal(listed.ok.length, 1);
  assert.deepEqual(listed.ok[0].excluded.includes("view:v"), true, "the unticked view is kept");
  assert.equal(listed.ok[0].kind, "schema");
  assert.ok(!JSON.stringify(listed.ok[0]).toLowerCase().includes("password"), "a profile holds no secret");

  // From the picker: Run compares with one click and keeps the view unticked.
  await openDialog(page);
  await page.waitFor(`${compareDialog}.querySelector('[data-field="compare-profile"]') !== null`);
  assert.equal(await page.eval(`${field("profile-run")}.disabled`), true, "Run needs a profile picked");
  await setValue(page, ".modal.schema-compare [data-field='profile-select']", listed.ok[0].id);
  await page.waitFor(`${field("profile-run")}.disabled === false`);
  await page.eval(`${field("profile-run")}.click()`);
  await page.waitFor(`${row("table:a")} !== null`, 30_000);
  assert.equal(await page.eval(ticked("table:a")), true);
  assert.equal(await page.eval(ticked("view:v")), false, "the same exclusion as when it was saved");
  await page.waitFor(`${preview}.includes('CREATE TABLE') && !${preview}.includes('CREATE VIEW')`, 10_000);

  // A name another profile has (whatever the case) cannot be taken by a new profile.
  await page.eval(`${buttonIn(compareDialog, "Back")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-body') === null`);
  await setValue(page, ".modal.schema-compare [data-field='profile-select']", "");
  await page.eval(`${buttonIn(compareDialog, "Compare")}.click()`);
  await page.waitFor(`${row("table:a")} !== null`, 30_000);
  await page.eval(`${field("save-profile")}.click()`);
  await setValue(page, ".modal.schema-compare [data-field='profile-name']", "drift");
  await page.waitFor(`${field("profile-save")}.disabled === true`);
  await page.eval(`${buttonIn(compareDialog, "Cancel")}.click()`);
  await page.waitFor(`${compareDialog} === null`);

  // The backend refuses a profile that names a connection that is gone, and a half-empty one.
  const base = listed.ok[0];
  const ghost = await invoke(page, "save_compare_profile", { profile: { ...base, id: "00000000-0000-4000-8000-00000000f001", name: "Ghost", source: { ...base.source, connection_id: "00000000-0000-4000-8000-00000000dead" } } });
  assert.match(ghost.err, /gone/);
  const blank = await invoke(page, "save_compare_profile", { profile: { ...base, id: "00000000-0000-4000-8000-00000000f002", name: "Blank", target: { ...base.target, schema: "" } } });
  assert.ok(blank.err, "a side without a schema is refused");
  assert.equal((await invoke(page, "list_compare_profiles", {})).ok.length, 1);

  // The scheduled comparison: a run with differences fails and says what differs.
  const taskId = "00000000-0000-4000-8000-00000000c0de";
  const task = {
    id: taskId,
    name: "Drift check",
    enabled: true,
    connection_id: base.source.connection_id,
    database: null,
    task: { kind: "compare", compare_id: base.id },
    repeat: { every: "day" },
    time: "07:00",
    timezone: "",
    folder: null,
    keep: 7,
    retries: 0,
    retry_minutes: 5,
  };
  const saved = await invoke(page, "save_schedule", { schedule: task });
  assert.equal(saved.err, undefined);
  assert.equal((await invoke(page, "save_schedule", { schedule: { ...task, task: { kind: "compare", compare_id: "00000000-0000-4000-8000-000000000000" } } })).err !== undefined, true, "a task of a profile that is gone is refused");
  await invoke(page, "run_schedule_now", { id: taskId });
  let run = null;
  for (let i = 0; i < 40 && !run; i++) {
    run = await lastRun(page, taskId);
    if (!run) await sleep(500);
  }
  assert.ok(run, "the run was recorded");
  assert.equal(run.ok, false, "differences fail the run");
  assert.match(run.message, /differences: 1 new, 1 changed/, run.message);

  // The profile is in use: it cannot be deleted.
  const refused = await invoke(page, "delete_compare_profile", { id: base.id });
  assert.match(refused.err, /Drift check/);

  // Once the target is like the source the run passes.
  const dst = new DatabaseSync(join(dir, `${DST_NAME}.db`));
  dst.exec("ALTER TABLE a ADD COLUMN x TEXT; CREATE TABLE b (id INTEGER PRIMARY KEY); CREATE VIEW v AS SELECT id FROM b;");
  dst.close();
  await invoke(page, "run_schedule_now", { id: taskId });
  let again = run;
  for (let i = 0; i < 40 && again.started === run.started; i++) {
    await sleep(500);
    again = (await lastRun(page, taskId)) ?? run;
  }
  assert.equal(again.ok, true, again.message);
  assert.match(again.message, /no differences/);

  // Deleted once the task is gone; the picker goes with it.
  await invoke(page, "delete_schedule", { id: taskId });
  assert.deepEqual((await invoke(page, "delete_compare_profile", { id: base.id })).ok, []);
  await openDialog(page);
  assert.equal(await page.eval(`${compareDialog}.querySelector('[data-field="compare-profile"]')`), null);
  await page.eval(`${buttonIn(compareDialog, "Cancel")}.click()`);
  await page.waitFor(`${compareDialog} === null`);
}
