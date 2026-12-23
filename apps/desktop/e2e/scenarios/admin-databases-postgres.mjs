// Databases view of the admin tab against the dev PostgreSQL: lists the databases with the
// current one marked and the server's own dimmed, creates a database (the preview, what the
// server refuses), copies it (the copy has the rows; a database in use is refused with a hint), changes its comment and limit and renames it (the encoding is refused with
// the server's reason), drops it only after its name is typed exactly, and offers nothing to
// change on a read-only connection.
import { DBS, assert, needs, sh } from "../grid-helpers.mjs";
import { spawn } from "../proc.mjs";
import { adminTab, openAdmin, showSection } from "../admin.mjs";
import {
  canRun,
  cancelDialog,
  dialog,
  inDialog,
  openDialog,
  runDialog,
  setField,
  setValue,
  usersConnections,
  waitPreview,
} from "../admin-users.mjs";

const DB = "pg";
const NAME = "QA V PostgreSQL";
const RO_NAME = "QA V PostgreSQL read-only";
const NEW = "e2e_dbm_new";
const RENAMED = "e2e_dbm_renamed";
const ROLE = "e2e_dbm_role";
const COPY = `${NEW}_copy`;
const COPY2 = "e2e_dbm_copy2";

export const skip = needs(DB);

const cleanup = () => sh(DB, `DROP DATABASE IF EXISTS ${NEW} WITH (FORCE); DROP DATABASE IF EXISTS ${RENAMED} WITH (FORCE); DROP DATABASE IF EXISTS ${COPY} WITH (FORCE); DROP DATABASE IF EXISTS ${COPY2} WITH (FORCE); DROP ROLE IF EXISTS ${ROLE};`);

export function setup({ dir }) {
  usersConnections(dir, [[NAME, DB], [RO_NAME, DB, "read_only = true\n"]], DBS);
}

const view = `${adminTab}.querySelector('[data-view="databases"]')`;
const row = (name) => `${view}?.querySelector('tr.admin-database[data-name="${name}"]')`;
const button = (action) => `${view}.querySelector('button[data-action="${action}"]')`;
const errorText = (page) => page.eval(`${inDialog('[data-field="run-error"]')}?.textContent ?? null`);

async function openDatabases(page, name) {
  await openAdmin(page, name, DB);
  await showSection(page, "Databases");
  await page.waitFor(`${view} !== null && ${view}.querySelector('tr.admin-database') !== null`, 20_000);
}

async function select(page, name) {
  await page.waitFor(`${row(name)} !== null`, 15_000);
  await page.eval(`${row(name)}.click()`);
  await page.waitFor(`${row(name)}.classList.contains('selected')`, 10_000);
}

/** The list: the current database marked, the server's own dimmed and not droppable. */
async function checkList(page) {
  assert.equal(await page.eval(`${view}.querySelectorAll('tr.admin-database[data-current="true"]').length`), 1);
  assert.equal(await page.eval(`${row("postgres")}.dataset.system`), "true");
  // Nothing selected: nothing to edit or drop.
  assert.equal(await page.eval(`${button("edit")}.disabled`), true);
  assert.equal(await page.eval(`${button("drop")}.disabled`), true);
  await select(page, "postgres");
  assert.equal(await page.eval(`${button("edit")}.disabled`), false);
  assert.equal(await page.eval(`${button("drop")}.disabled`), true, "a system database cannot be dropped");
  const current = await page.eval(`${view}.querySelector('tr.admin-database[data-current="true"]').dataset.name`);
  await select(page, current);
  assert.equal(await page.eval(`${button("drop")}.disabled`), true, "the current database cannot be dropped");

  // The filter narrows the list; nothing matching says so.
  const search = '[data-view="databases"] input[type=search]';
  await setValue(page, search, "nothing-like-this");
  await page.waitFor(`${view}.querySelector('.admin-empty')?.textContent === 'No databases match.'`);
  await setValue(page, search, "");
  await page.waitFor(`${view}.querySelector('.admin-empty') === null`);
}

/** New: what stops it, the preview, the server's refusal of a name that exists, the result. */
async function create(page) {
  await openDialog(page, button("new"));
  assert.match(await waitPreview(page, "Type a name."), /Type a name\./);
  assert.equal(await canRun(page), false);
  await setField(page, "limit", "abc");
  await setField(page, "name", NEW);
  await waitPreview(page, "The connection limit is a whole number.");
  assert.equal(await canRun(page), false);
  await setField(page, "limit", "5");
  await setField(page, "comment", "made by the e2e");
  const shown = await waitPreview(page, "CONNECTION LIMIT");
  assert.ok(shown.includes(`CREATE DATABASE ${NEW}`), shown);
  assert.ok(shown.includes("CONNECTION LIMIT 5"), shown);

  // A name that exists: the server's refusal shows in the dialog, which stays open.
  await setField(page, "name", "postgres");
  await waitPreview(page, "CREATE DATABASE postgres");
  await page.eval(`${inDialog('button[data-action="run"]')}.click()`);
  await page.waitFor(`${inDialog('[data-field="run-error"]')} !== null`, 15_000);
  assert.match(await errorText(page), /already exists/);
  await setField(page, "name", NEW);
  await waitPreview(page, `CREATE DATABASE ${NEW}`);
  await runDialog(page);

  await page.waitFor(`${row(NEW)} !== null`, 15_000);
  assert.equal(sh(DB, `SELECT datconnlimit FROM pg_database WHERE datname = '${NEW}'`), "5");
  assert.equal(sh(DB, `SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = '${NEW}'`), "made by the e2e");
  assert.equal(await page.eval(`${row(NEW)}.querySelector('.admin-query').textContent`), "made by the e2e");
}

const cell = (privilege) => inDialog(`input[data-principal="${ROLE}"][data-privilege="${privilege}"]`);
const granted = () =>
  sh(DB, `SELECT count(*) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = '${NEW}' AND a.privilege_type = 'CONNECT' AND a.grantee = '${ROLE}'::regrole`);

/** Permissions: the matrix lists the roles against the database's privileges, a toggle only
 *  marks a cell, the preview shows the GRANT and the REVOKE, Reset undoes the marks, Apply
 *  runs the statements and a new matrix reads them back. */
async function permissions(page) {
  sh(DB, `CREATE ROLE ${ROLE} NOLOGIN`);
  await select(page, NEW);
  assert.equal(await page.eval(`${button("permissions")}.disabled`), false);
  await openDialog(page, button("permissions"));
  await page.waitFor(`${cell("CONNECT")} !== null && ${cell("CONNECT")}.disabled === false`, 20_000);
  const privileges = await page.eval(`[...${dialog}.querySelectorAll('thead th.permission-cell')].map((th) => th.textContent)`);
  assert.ok(privileges.includes("CONNECT") && privileges.includes("CREATE"), privileges.join());
  assert.equal(await page.eval(`${cell("CONNECT")}.checked`), false);
  assert.equal(await canRun(page), false, "no change yet");
  assert.equal(await page.eval(`${inDialog('[data-field="preview"]')}.textContent`), "No changes.");

  // The filter keeps the role only.
  await setField(page, "filter", "no-such-principal");
  await page.waitFor(`${cell("CONNECT")} === null`, 5_000);
  await setField(page, "filter", ROLE);
  await page.waitFor(`${cell("CONNECT")} !== null`, 5_000);

  // A toggle marks the cell and writes the GRANT; a second toggle takes both back.
  await page.eval(`${cell("CONNECT")}.click()`);
  assert.ok((await waitPreview(page, "GRANT")).includes(`GRANT CONNECT ON DATABASE ${NEW} TO ${ROLE}`));
  assert.equal(await page.eval(`${cell("CONNECT")}.closest('td').dataset.dirty`), "true");
  await page.eval(`${cell("CONNECT")}.click()`);
  await page.waitFor(`${inDialog('[data-field="preview"]')}.textContent === 'No changes.'`, 5_000);
  await page.eval(`${cell("CONNECT")}.click()`);
  await waitPreview(page, "GRANT");
  // Reset puts everything back.
  await page.eval(`${inDialog('button[data-action="reset"]')}.click()`);
  await page.waitFor(`${cell("CONNECT")}.checked === false && ${inDialog('[data-field="preview"]')}.textContent === 'No changes.'`, 5_000);
  assert.equal(await canRun(page), false);

  await page.eval(`${cell("CONNECT")}.click()`);
  await waitPreview(page, `GRANT CONNECT ON DATABASE ${NEW} TO ${ROLE}`);
  await page.eval(`${inDialog('button[data-action="run"]')}.click()`);
  await page.waitFor(`${inDialog('[data-field="applied"]')} !== null`, 15_000);
  assert.equal(granted(), "1");
  // Read back: the cell is checked and no longer marked.
  await page.waitFor(`${cell("CONNECT")}.checked === true && ${cell("CONNECT")}.closest('td').dataset.dirty === 'false'`, 15_000);
  await cancelDialog(page);

  // A new matrix shows it checked; taking it away writes a REVOKE.
  await openDialog(page, button("permissions"));
  await page.waitFor(`${cell("CONNECT")} !== null && ${cell("CONNECT")}.disabled === false`, 20_000);
  assert.equal(await page.eval(`${cell("CONNECT")}.checked`), true);
  await page.eval(`${cell("CONNECT")}.click()`);
  assert.ok((await waitPreview(page, "REVOKE")).includes(`REVOKE CONNECT ON DATABASE ${NEW} FROM ${ROLE}`));
  await page.eval(`${inDialog('button[data-action="run"]')}.click()`);
  await page.waitFor(`${inDialog('[data-field="applied"]')} !== null`, 15_000);
  assert.equal(granted(), "0");
  await cancelDialog(page);
}

/** Holds a session open in `NEW` (the template of a copy) until the returned function runs. */
async function holdSession() {
  const child = spawn("docker", DBS[DB].shell, { stdio: ["pipe", "ignore", "ignore"] });
  child.stdin.write(`\\c ${NEW}\nSELECT pg_sleep(120);\n`);
  const deadline = Date.now() + 15_000;
  while (sh(DB, `SELECT count(*) FROM pg_stat_activity WHERE datname = '${NEW}'`) === "0") {
    if (Date.now() > deadline) throw new Error("the held session never connected");
    await new Promise((r) => setTimeout(r, 250));
  }
  return () => child.kill();
}

/** Copy: the form starts from the database (the name suggested, the template fixed), a name
 *  that exists is refused by the server, a template in use is refused with a hint, and the
 *  copy has the rows of the source. */
async function copy(page) {
  sh(DB, `\\c ${NEW}\nCREATE TABLE kept (id int); INSERT INTO kept VALUES (1), (2), (3);`);
  await select(page, NEW);
  assert.equal(await page.eval(`${button("copy")}.disabled`), false);
  await openDialog(page, button("copy"));
  assert.equal(await page.eval(inDialog('[data-field="name"]') + ".value"), COPY);
  assert.equal(await page.eval(inDialog('[data-field="template"]') + ".value"), NEW);
  assert.equal(await page.eval(inDialog('[data-field="template"]') + ".disabled"), true);
  assert.ok((await waitPreview(page, "TEMPLATE")).includes(`CREATE DATABASE ${COPY} TEMPLATE ${NEW}`));

  // An empty name cannot run; a name that exists is refused by the server.
  await setField(page, "name", "");
  await waitPreview(page, "Type a name.");
  assert.equal(await canRun(page), false);
  await setField(page, "name", "postgres");
  await waitPreview(page, "CREATE DATABASE postgres TEMPLATE");
  await page.eval(`${inDialog('button[data-action="run"]')}.click()`);
  await page.waitFor(`${inDialog('[data-field="run-error"]')} !== null`, 15_000);
  assert.match(await errorText(page), /already exists/);
  assert.equal(await page.eval(`${inDialog('[data-field="run-hint"]')}`), null, "no hint for another refusal");

  // A session in the template: the server refuses and the dialog says what to do.
  const release = await holdSession();
  try {
    await setField(page, "name", COPY);
    await waitPreview(page, `CREATE DATABASE ${COPY}`);
    await page.eval(`${inDialog('button[data-action="run"]')}.click()`);
    await page.waitFor(`${inDialog('[data-field="run-hint"]')} !== null`, 15_000);
    assert.match(await errorText(page), /being accessed by other users/);
    assert.equal(sh(DB, `SELECT count(*) FROM pg_database WHERE datname = '${COPY}'`), "0");
  } finally {
    release();
  }
  await cancelDialog(page);
  sh(DB, `SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '${NEW}'`);

  // Free again: the copy is made and has the rows.
  await openDialog(page, button("copy"));
  await setField(page, "name", COPY2);
  await waitPreview(page, `CREATE DATABASE ${COPY2}`);
  await runDialog(page);
  await page.waitFor(`${row(COPY2)} !== null`, 15_000);
  assert.equal(sh(DB, `\\c ${COPY2}\nSELECT count(*) FROM kept;`).split("\n").pop(), "3");

  // The suggested name is still the first free one.
  await select(page, NEW);
  await openDialog(page, button("copy"));
  assert.equal(await page.eval(inDialog('[data-field="name"]') + ".value"), COPY);
  await cancelDialog(page);
}

/** Edit: the form starts from the database, nothing to change cannot run, the encoding is
 *  refused with the server's reason, then comment, limit and a rename go through. */
async function edit(page) {
  await select(page, NEW);
  await openDialog(page, button("edit"));
  assert.equal(await page.eval(inDialog('[data-field="name"]') + ".disabled"), true);
  assert.equal(await page.eval(inDialog('[data-field="limit"]') + ".value"), "5");
  assert.equal(await page.eval(inDialog('[data-field="comment"]') + ".value"), "made by the e2e");
  await page.waitFor(`${inDialog('[data-field="preview-error"]')} !== null`, 10_000);
  assert.equal(await canRun(page), false, "nothing to change");

  await setField(page, "encoding", "LATIN1");
  await page.waitFor(`${inDialog('[data-field="preview-error"]')}?.textContent.length > 0`, 10_000);
  assert.equal(await canRun(page), false, "an encoding change is refused");
  await setField(page, "encoding", await page.eval(`${row(NEW)}.children[2].textContent`));

  await setField(page, "comment", "changed by the e2e");
  await setField(page, "limit", "");
  await setField(page, "rename-to", RENAMED);
  const shown = await waitPreview(page, "RENAME TO");
  assert.ok(shown.includes(`ALTER DATABASE ${NEW} CONNECTION LIMIT -1`) || shown.includes("CONNECTION LIMIT -1"), shown);
  assert.ok(shown.includes(`RENAME TO ${RENAMED}`), shown);
  await runDialog(page);

  await page.waitFor(`${row(RENAMED)} !== null && ${row(NEW)} === null`, 15_000);
  assert.equal(sh(DB, `SELECT datconnlimit FROM pg_database WHERE datname = '${RENAMED}'`), "-1");
  assert.equal(await page.eval(`${row(RENAMED)}.querySelector('.admin-query').textContent`), "changed by the e2e");
}

/** Drop: the button stays off until the name is typed exactly. */
async function drop(page) {
  await select(page, RENAMED);
  await openDialog(page, button("drop"));
  assert.ok((await waitPreview(page, "DROP DATABASE")).includes(`DROP DATABASE ${RENAMED}`));
  assert.equal(await canRun(page), false);
  await setField(page, "confirm", "e2e_dbm_renam");
  assert.equal(await canRun(page), false, "a part of the name");
  await setField(page, "confirm", RENAMED.toUpperCase());
  assert.equal(await canRun(page), false, "another case");
  await setField(page, "confirm", `${RENAMED} `);
  assert.equal(await canRun(page), false, "a trailing space");
  // Cancelling drops nothing.
  await cancelDialog(page);
  assert.equal(sh(DB, `SELECT count(*) FROM pg_database WHERE datname = '${RENAMED}'`), "1");

  await openDialog(page, button("drop"));
  await waitPreview(page, `DROP DATABASE ${RENAMED}`);
  await page.eval(`${inDialog('input[data-field="force"]')}?.click()`);
  await setField(page, "confirm", RENAMED);
  await page.waitFor(`${inDialog('button[data-action="run"]')}.disabled === false`, 10_000);
  await runDialog(page);
  await page.waitFor(`${row(RENAMED)} === null`, 15_000);
  assert.equal(sh(DB, `SELECT count(*) FROM pg_database WHERE datname = '${RENAMED}'`), "0");
}

export default async function (page) {
  cleanup();
  try {
    await openDatabases(page, NAME);
    await checkList(page);
    await create(page);
    await permissions(page);
    await copy(page);
    await edit(page);
    await drop(page);

    // A read-only connection lists the databases and changes nothing.
    await openDatabases(page, RO_NAME);
    assert.equal(await page.eval(`${button("new")}.disabled`), true);
    await select(page, "postgres");
    assert.equal(await page.eval(`${button("edit")}.disabled`), true);
    assert.equal(await page.eval(`${button("drop")}.disabled`), true);
    assert.equal(await page.eval(`${button("new")}.title`), "The connection is read-only");
    assert.equal(await page.eval(`${button("permissions")}.disabled`), true);
    assert.equal(await page.eval(`${button("copy")}.disabled`), true);
    assert.equal(await page.eval(`${dialog}`), null);
  } finally {
    cleanup();
  }
}
