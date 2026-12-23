import { useEffect, useRef, useState } from "react";
import { api, type CompareProfile, type DataDiff, type RowChange, type SavedConnection, type SchemaMeta, toCommandError } from "../api";
import { workbench } from "../workbench";
import { t } from "../i18n";
import { commentHeader, compareTargets } from "./script";
import { ApplySyncDialog } from "./ApplySyncDialog";
import { DataCompareOptions } from "./DataCompareOptions";
import { CompareProfilePicker, SaveCompareProfile, useCompareProfiles } from "./CompareProfileBar";
import { choicesOf, dataOf, profilesFor, resolve, sideOf } from "./compareProfilesModel";
import { choicesProblem, compareOptions, emptyChoices, suggestMapping, type TableChoices } from "./dataSyncModel";

interface Props {
  connection: SavedConnection;
  database: string | null;
  schema: string;
  table: string;
  onClose: () => void;
}

/** A value as the samples show it: NULL apart from the empty string. */
const cell = (v: string | null) => (v === null ? "NULL" : v);

/** The kind of a sampled difference, as seen from the source. */
const KINDS = {
  added: () => t("Only in source"),
  changed: () => t("Changed"),
  removed: () => t("Only in target"),
};

/** What the choices lack, as the dialog says it. */
function problemText(problem: string): string {
  const [kind, column = ""] = problem.split(":");
  switch (kind) {
    case "key":
      return t("{column} is part of the key: it cannot be left out.", { column });
    case "twice":
      return t("Two columns go to {column} of the target.", { column });
    case "missing":
      return t("The target has no column {column}.", { column });
    default:
      return t("The key column {column} has no column in the target.", { column });
  }
}

/** One sampled difference: its key and, for a changed row, each cell as `column: target → source`. */
function Sample({ row }: { row: RowChange }) {
  return (
    <li>
      <div className="lint-head">
        <span className="lint-kind">{KINDS[row.change]()}</span>
        <code>{row.key.map(cell).join(", ")}</code>
      </div>
      {row.cells.map((c) => (
        <div key={c.column} className="small">
          <code>
            {c.column}: {cell(c.target)} → {cell(c.source)}
          </code>
        </div>
      ))}
    </li>
  );
}

/** Compares a table with another one of the same kind of database, here or on another
 *  connection, matching rows by key, and opens on the target the script that makes it like
 *  this one: rows inserted, updated and, when asked, deleted. The script is reviewed and run
 *  in the SQL editor. */
export function DataCompareDialog({ connection, database, schema, table, onClose }: Props) {
  const { targets, initial } = compareTargets(connection);
  const [target, setTarget] = useState<SavedConnection>(initial);
  const [schemas, setSchemas] = useState<SchemaMeta[]>([]);
  const [targetSchema, setTargetSchema] = useState("");
  const [tables, setTables] = useState<string[]>([]);
  const [targetTable, setTargetTable] = useState("");
  const [choices, setChoices] = useState<TableChoices>(emptyChoices);
  const [sourceColumns, setSourceColumns] = useState<string[]>([]);
  const [targetColumns, setTargetColumns] = useState<string[]>([]);
  /** The statements the Apply dialog is open for. */
  const [applying, setApplying] = useState<string[] | null>(null);
  const [applied, setApplied] = useState(false);
  const { filter, deleteMissing } = choices;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [diff, setDiff] = useState<DataDiff | null>(null);
  const profiles = useCompareProfiles();
  const [active, setActive] = useState<CompareProfile | null>(null);
  /** What a picked profile wants from the target while its schemas, tables and columns load. */
  const wanted = useRef<{ profile: CompareProfile; run: boolean } | null>(null);
  const [autoRun, setAutoRun] = useState(0);
  const sameConnection = target.id === connection.id;
  const targetDatabase = sameConnection ? database : null;

  useEffect(() => {
    // The schemas of a target left before they came must not replace the new target's.
    let current = true;
    setSchemas([]);
    // Nor its schema, table, result or error stay: Compare waits for a table of this target.
    setTargetSchema("");
    setTables([]);
    setTargetTable("");
    setError(null);
    setDiff(null);
    workbench()
      .sideSession(target, targetDatabase)
      .then(async (sid) => {
        if (sid === null || !current) return;
        const all = await api.listSchemas(sid);
        if (!current) return;
        setSchemas(all);
        const want = wanted.current?.profile.target.schema;
        if (want !== undefined && !all.some((s) => s.name === want)) return lost(t("The schema {schema} is not in the target any more.", { schema: want }));
        setTargetSchema(want ?? (all.find((s) => s.name === schema) ?? all.find((s) => s.current) ?? all[0])?.name ?? "");
      })
      .catch((e) => current && setError(toCommandError(e).message));
    return () => {
      current = false;
    };
  }, [target.id]);

  useEffect(() => {
    // The tables of a schema left before they came must not replace the new schema's.
    let current = true;
    setTables([]);
    setTargetTable("");
    setDiff(null);
    if (targetSchema === "") return;
    workbench()
      .sideSession(target, targetDatabase)
      .then(async (sid) => {
        if (sid === null || !current) return;
        const all = (await api.listObjects(sid, targetSchema))
          .filter((o) => o.kind === "table")
          .map((o) => o.name)
          // A table is not compared with itself.
          .filter((n) => !(sameConnection && targetSchema === schema && n === table));
        if (!current) return;
        setTables(all);
        const want = wanted.current?.profile.target.table;
        if (want && !all.includes(want)) return lost(t("The table {table} is not in the target any more.", { table: want }));
        setTargetTable(want ?? (all.includes(table) ? table : ""));
      })
      .catch((e) => current && setError(toCommandError(e).message));
    return () => {
      current = false;
    };
  }, [target.id, targetSchema]);

  useEffect(() => {
    // The columns of both tables, for the key, the mapping and what is left out.
    let current = true;
    setTargetColumns([]);
    if (targetTable === "") return;
    (async () => {
      const source = await workbench().sideSession(connection, database);
      const to = await workbench().sideSession(target, targetDatabase);
      if (source === null || to === null) return;
      const [mine, theirs] = await Promise.all([api.tableDetails(source, schema, table), api.tableDetails(to, targetSchema, targetTable)]);
      if (!current) return;
      const from = mine.columns.map((c) => c.name);
      const names = theirs.columns.map((c) => c.name);
      setSourceColumns(from);
      setTargetColumns(names);
      // A new pair starts from the columns that read the same; what was typed stays.
      const want = wanted.current;
      wanted.current = null;
      if (want?.profile.data) {
        setChoices(choicesOf(want.profile.data));
        if (want.run) setAutoRun((n) => n + 1);
        return;
      }
      setChoices((c) => ({ ...c, key: [], exclude: [], mapping: suggestMapping(from, names) }));
    })().catch((e) => current && setError(toCommandError(e).message));
    return () => {
      current = false;
    };
  }, [target.id, targetSchema, targetTable]);

  const problem = choicesProblem(choices, sourceColumns, targetColumns);

  /** A picked profile found something of its target gone: it stops, and says so. */
  function lost(message: string) {
    wanted.current = null;
    setError(message);
  }

  /** Fills the pickers and the choices from a saved comparison, and runs it when asked. */
  function pick(profile: CompareProfile | null, run: boolean) {
    setActive(profile);
    if (!profile) return;
    const sides = resolve(profile, workbench().connections());
    if ("missing" in sides) return;
    setDiff(null);
    setError(null);
    const to = profile.target;
    if (sides.target.id === target.id && to.schema === targetSchema && to.table === targetTable && profile.data) {
      // Nothing to load: the pair is on screen already.
      setChoices(choicesOf(profile.data));
      if (run) setAutoRun((n) => n + 1);
      return;
    }
    wanted.current = { profile, run };
    if (sides.target.id !== target.id) setTarget(sides.target);
    else if (to.schema !== targetSchema) setTargetSchema(to.schema);
    else setTargetTable(to.table ?? "");
  }

  useEffect(() => {
    if (autoRun > 0 && problem === null) void compare();
  }, [autoRun]);
  const renames = compareOptions(choices, sourceColumns).column_map != null;

  async function compare() {
    setBusy(true);
    setError(null);
    setDiff(null);
    try {
      const source = await workbench().sideSession(connection, database);
      const to = await workbench().sideSession(target, targetDatabase);
      if (source === null || to === null) return;
      const options = compareOptions(choices, sourceColumns);
      setDiff(await api.compareTableData(source, { schema, name: table }, to, { schema: targetSchema, name: targetTable }, options));
    } catch (e) {
      setError(toCommandError(e).message);
    } finally {
      setBusy(false);
    }
  }

  function openScript(result: DataDiff) {
    const head = commentHeader(
      t("Makes {target} like {source}", { target: `${target.name} · ${targetSchema}.${targetTable}`, source: `${connection.name} · ${schema}.${table}` }),
      result.warnings,
    );
    const sql = `${result.statements.join(";\n")};\n`;
    workbench().openTab("query", target.id, { sql: `${head}${sql}`, database: targetDatabase });
    onClose();
  }

  const total = diff === null ? 0 : diff.added + diff.changed + diff.removed;

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="modal schema-lint data-compare" onKeyDown={(e) => e.key === "Escape" && !busy && onClose()}>
        <h2>{t("Compare the data of {table} with…", { table })}</h2>
        <p className="muted small">
          {t("Rows are matched by the key of {table}. The script makes the target table like it: rows inserted, updated and, if asked, deleted. It opens in the SQL editor of the target, to review before running.", { table })}
        </p>
        <CompareProfilePicker
          profiles={profilesFor(profiles.all, "table_data", sideOf(connection.id, database, schema, table))}
          connections={workbench().connections()}
          disabled={busy}
          active={active}
          onPick={pick}
          onError={setError}
          onDelete={profiles.remove}
        />
        <div className="row">
          <label className="field grow">
            <span>{t("Connection")}</span>
            <select value={target.id} disabled={busy} onChange={(e) => {
                setActive(null);
                setTarget(targets.find((c) => c.id === e.target.value) ?? connection);
              }}
            >
              {targets.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.name}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            <span>{t("Schema")}</span>
            <select
              value={targetSchema}
              disabled={busy}
              onChange={(e) => {
                setActive(null);
                setTargetSchema(e.target.value);
              }}
            >
              {schemas.map((s) => (
                <option key={s.name}>{s.name}</option>
              ))}
            </select>
          </label>
          <label className="field">
            <span>{t("Table")}</span>
            <select
              value={targetTable}
              disabled={busy}
              onChange={(e) => {
                setActive(null);
                setTargetTable(e.target.value);
                setDiff(null);
              }}
            >
              {targetTable === "" && tables.length > 0 && (
                <option value="" disabled>
                  {t("Choose a table")}
                </option>
              )}
              {tables.map((n) => (
                <option key={n}>{n}</option>
              ))}
            </select>
          </label>
        </div>
        <label className="field">
          <span>{t("Filter (WHERE)")}</span>
          <input
            value={filter}
            disabled={busy}
            spellCheck={false}
            onChange={(e) => {
              setChoices({ ...choices, filter: e.target.value });
              setDiff(null);
            }}
          />
        </label>
        {renames && (
          <label className="field">
            <span>{t("Filter for the target (WHERE, with its column names)")}</span>
            <input
              value={choices.targetFilter}
              disabled={busy}
              spellCheck={false}
              data-field="target-filter"
              onChange={(e) => {
                setChoices({ ...choices, targetFilter: e.target.value });
                setDiff(null);
              }}
            />
          </label>
        )}
        <label className="check">
          <input
            type="checkbox"
            checked={deleteMissing}
            disabled={busy}
            data-field="delete-missing"
            onChange={(e) => {
              setChoices({ ...choices, deleteMissing: e.target.checked });
              setDiff(null);
            }}
          />
          <span>{t("Delete rows missing from the source")}</span>
        </label>
        {targetTable !== "" && sourceColumns.length > 0 && (
          <DataCompareOptions
            choices={choices}
            source={sourceColumns}
            target={targetColumns}
            disabled={busy}
            onChange={(c) => {
              setChoices(c);
              setDiff(null);
            }}
          />
        )}
        {problem !== null && <div className="notice warn small" data-field="choices-problem">{problemText(problem)}</div>}
        {diff !== null && (
          <>
            <div className="small data-diff-counts">
              <span>{t("Same")}: {diff.same}</span>
              {" · "}
              <span>{t("Only in source → inserted")}: {diff.added}</span>
              {" · "}
              <span>{t("Changed → updated")}: {diff.changed}</span>
              {" · "}
              <span>{deleteMissing ? t("Only in target → deleted") : t("Only in target → kept")}: {diff.removed}</span>
            </div>
            {diff.warnings.map((w) => (
              <div key={w} className="notice small">
                {w}
              </div>
            ))}
            {total === 0 && <div className="notice small">{t("The tables have the same rows")}</div>}
            {diff.samples.length > 0 && (
              <ul className="lint-findings">
                {diff.samples.map((row, i) => (
                  <Sample key={i} row={row} />
                ))}
              </ul>
            )}
            {total > diff.samples.length && (
              <div className="muted small">{t("First {shown} of {total} differences", { shown: diff.samples.length, total })}</div>
            )}
          </>
        )}
        {error && <div className="notice error small">{error}</div>}
        <div className="actions">
          <SaveCompareProfile
            active={active}
            all={profiles.all}
            disabled={busy || !targetTable || problem !== null}
            save={profiles.save}
            onSaved={setActive}
            build={(name, id) => ({
              id: active?.id ?? id,
              name,
              kind: "table_data",
              source: sideOf(connection.id, database, schema, table),
              target: sideOf(target.id, targetDatabase, targetSchema, targetTable),
              output: null,
              excluded: [],
              data: dataOf(choices),
            })}
          />
          <span className="spacer" />
          <button type="button" disabled={busy} onClick={onClose}>
            {t("Close")}
          </button>
          {diff !== null && diff.statements.length > 0 && (
            <>
              <button type="button" disabled={busy} onClick={() => openScript(diff)}>
                {t("Open script")}
              </button>
              <button type="button" data-field="apply" disabled={busy} onClick={() => {
                  setApplied(false);
                  setApplying(diff.statements);
                }}>
                {t("Apply to target…")}
              </button>
            </>
          )}
          <button type="button" className="primary" disabled={busy || !targetTable || problem !== null} onClick={() => void compare()}>
            {busy ? t("Comparing…") : t("Compare")}
          </button>
        </div>
      </div>
      {applying !== null && (
        <ApplySyncDialog
          connection={target}
          database={targetDatabase}
          title={t("Apply to {target}", { target: `${targetSchema}.${targetTable}` })}
          statements={applying}
          onFinished={(outcome) => {
            if (outcome.ok) setApplied(true);
          }}
          onClose={() => {
            setApplying(null);
            // After a run the comparison is stale: compare again to show what is left.
            if (applied) void compare();
          }}
        />
      )}
    </div>
  );
}
