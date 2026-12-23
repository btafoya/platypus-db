// Group W. Compare with… as a checklist: differences grouped by kind with a badge and a box each
// (what only the target has starts unticked), a filter, select all/none, the definitions of the
// row side by side, the script following the boxes, Apply to target… with a confirmation (the
// target schema typed when the script drops), "nothing to change" after the apply, Back, and the
// refusal on a read-only target. SQLite only: two files and a third, read-only one.
// Not runnable on Linux (the E2E runner is Windows-only); written against the markup of
// src/schema/CompareResult.tsx.
import assert from "node:assert/strict";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { ENGINES, PLACES, SRC, buttonIn, compareDialog, needsEngines, openPath, rowMenu, saveEngines } from "../schema-compare-helpers.mjs";

export const skip = needsEngines("sqlite");
const RO = "qa3s_ro";
const RO_ID = "00000000-0000-4000-8000-0000000c3003";

export function setup({ dir }) {
  ENGINES.sqlite.seed(dir, SRC, `CREATE TABLE a (id INTEGER PRIMARY KEY, x TEXT); CREATE TABLE b (id INTEGER PRIMARY KEY); CREATE VIEW v AS SELECT id FROM b;`);
  ENGINES.sqlite.seed(dir, "qa3s_dst", `CREATE TABLE a (id INTEGER PRIMARY KEY); CREATE TABLE old_t (id INTEGER PRIMARY KEY);`);
  ENGINES.sqlite.seed(dir, RO, `CREATE TABLE z (id INTEGER PRIMARY KEY);`);
  saveEngines(dir, ["sqlite"], [{ id: RO_ID, name: "QA3 SQLite ro", body: `driver = "sqlite"\ndatabase = '${join(dir, `${RO}.db`)}'\nread_only = true` }]);
}

const names = (dir) => {
  const db = new DatabaseSync(join(dir, "qa3s_dst.db"));
  try {
    return db.prepare("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name").all().map((r) => r.name);
  } finally {
    db.close();
  }
};

const row = (id) => `${compareDialog}.querySelector('.compare-row[data-id="${id}"]')`;
const ticked = (id) => `${row(id)}.querySelector('input').checked`;
const preview = `(${compareDialog}.querySelector('.compare-preview')?.textContent ?? '')`;

const setInput = (page, selector, value) =>
  page.eval(`(() => {
    const el = ${compareDialog}.querySelector(${JSON.stringify(selector)});
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);

async function pickTarget(page, connection) {
  await page.eval(`(() => {
    const s = ${compareDialog}.querySelectorAll('select')[0];
    const o = [...s.options].find(o => o.textContent === ${JSON.stringify(connection)});
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(s, o.value);
    s.dispatchEvent(new Event('change', { bubbles: true }));
  })()`);
  await page.waitFor(`${compareDialog}.querySelectorAll('select')[1].value === 'main'`, 20_000);
}

async function openCompare(page, connection) {
  const p = PLACES.sqlite;
  await rowMenu(page, p.chain, p.last, "Compare with");
  await page.waitFor(`${compareDialog} !== null`);
  await pickTarget(page, connection);
  await page.eval(`${buttonIn(compareDialog, "Compare")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-body, .notice') !== null`, 30_000);
}

export default async function (page, { dir }) {
  const p = PLACES.sqlite;
  await openPath(page, [...p.chain, p.last]);
  await openCompare(page, "QA3 SQLite dst");

  // The list: a group per kind, a badge per row, what only the target has is not ticked.
  await page.waitFor(`${row("table:a")} !== null`);
  assert.deepEqual(await page.eval(`[...${compareDialog}.querySelectorAll('.compare-group')].map(g => g.dataset.kind)`), ["table", "view"]);
  assert.equal(await page.eval(ticked("table:a")), true);
  assert.equal(await page.eval(ticked("table:b")), true);
  assert.equal(await page.eval(ticked("view:v")), true);
  assert.equal(await page.eval(ticked("table:old_t")), false, "a drop starts unticked");
  assert.equal(await page.eval(`${row("table:old_t")}.querySelector('.compare-badge').classList.contains('gone')`), true);
  assert.equal(await page.eval(`${row("table:b")}.querySelector('.compare-badge').classList.contains('new')`), true);

  // The definitions of the row side by side.
  await page.eval(`${row("table:a")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-defs').textContent.includes('x')`);
  assert.ok(await page.eval(`${compareDialog}.querySelectorAll('.compare-defs-head').length === 2`));

  // The preview follows the boxes.
  await page.waitFor(`${preview}.includes('CREATE VIEW')`, 10_000);
  await page.eval(`${row("view:v")}.querySelector('input').click()`);
  await page.waitFor(`${preview}.includes('CREATE TABLE') && !${preview}.includes('CREATE VIEW')`, 10_000);
  assert.ok(!(await page.eval(`${preview}.includes('DROP TABLE')`)), "the unticked drop is not in the script");

  // Select none: no script, nothing to apply; the filter narrows the list.
  await page.eval(`${buttonIn(compareDialog, "Select none")}.click()`);
  await page.waitFor(`${preview}.includes('Tick a difference')`, 10_000);
  assert.equal(await page.eval(`${buttonIn(compareDialog, "Apply to target")}.disabled`), true);
  assert.equal(await page.eval(`${buttonIn(compareDialog, "Open in editor")}.disabled`), true);
  await setInput(page, ".compare-filter", "old");
  await page.waitFor(`${compareDialog}.querySelectorAll('.compare-row').length === 1`);
  await setInput(page, ".compare-filter", "no such object");
  await page.waitFor(`${compareDialog}.querySelector('.compare-empty') !== null`);
  await setInput(page, ".compare-filter", "");
  await page.waitFor(`${compareDialog}.querySelectorAll('.compare-row').length === 4`);

  // Everything ticked, the drop included: the script drops, so the target schema is typed.
  await page.eval(`${buttonIn(compareDialog, "Select all")}.click()`);
  await page.waitFor(`${preview}.includes('DROP TABLE')`, 10_000);
  await page.waitFor(`${compareDialog}.querySelector('.compare-drops') !== null`);
  await page.waitFor(`${buttonIn(compareDialog, "Apply to target")}.disabled === false`, 10_000);
  await page.eval(`${buttonIn(compareDialog, "Apply to target")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-confirm') !== null`);
  const confirm = `${compareDialog}.querySelector('[data-action="confirm-apply"]')`;
  assert.equal(await page.eval(`${confirm}.disabled`), true, "the drop needs the schema typed");
  await setInput(page, '[data-field="confirm"]', "mai");
  assert.equal(await page.eval(`${confirm}.disabled`), true, "a part of the name is not enough");
  await setInput(page, '[data-field="confirm"]', "main");
  await page.waitFor(`${confirm}.disabled === false`);
  await page.eval(`${confirm}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-applied') !== null || ${compareDialog}.querySelector('.compare-error') !== null`, 30_000);
  assert.equal(await page.eval(`${compareDialog}.querySelector('.compare-error')?.textContent ?? null`), null);
  assert.deepEqual(names(dir), ["a", "b", "v"], "the target is like the source");

  // Compare again: nothing left.
  await page.eval(`${buttonIn(compareDialog, "Compare again")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.notice') !== null`, 30_000);
  assert.match(await page.eval(`${compareDialog}.querySelector('.notice').textContent`), /nothing to change/);
  await page.eval(`${buttonIn(compareDialog, "Cancel")}.click()`);
  await page.waitFor(`${compareDialog} === null`);

  // Back returns to the pick of the target.
  await rowMenu(page, p.chain, p.last, "Compare with");
  await page.waitFor(`${compareDialog} !== null`);
  await pickTarget(page, "QA3 SQLite ro");
  await page.eval(`${buttonIn(compareDialog, "Compare")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-body') !== null`, 30_000);
  // A read-only target: the script can be opened, not applied, and the reason is given.
  assert.equal(await page.eval(`${buttonIn(compareDialog, "Apply to target")}.disabled`), true);
  assert.match(await page.eval(`${compareDialog}.querySelector('.compare-readonly')?.textContent ?? ''`), /read-only/);
  await page.eval(`${buttonIn(compareDialog, "Back")}.click()`);
  await page.waitFor(`${compareDialog}.querySelector('.compare-body') === null && ${buttonIn(compareDialog, "Compare")} !== undefined`);
  await page.eval(`${buttonIn(compareDialog, "Cancel")}.click()`);
  await page.waitFor(`${compareDialog} === null`);
}
