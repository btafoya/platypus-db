import { useEffect, useRef, useState } from "react";
import { api, type CompareProfile, type SavedConnection, type SchemaMeta, type SchemaStatements, type TableSyncSummary, toCommandError } from "../api";
import { workbench } from "../workbench";
import { t, plural } from "../i18n";
import { compareTargets } from "./script";
import { CompareProfilePicker, SaveCompareProfile, useCompareProfiles } from "./CompareProfileBar";
import { profilesFor, resolve, sideOf, unticked, withoutExcluded } from "./compareProfilesModel";
import { ApplySyncDialog, type SyncOutcome } from "./ApplySyncDialog";
import {
  changesOf,
  defaultTicked,
  failedNumber,
  setAllTicked,
  tableResults,
  tickable,
  tickedTables,
  totals,
  type TableOutcome,
  type TableResult,
} from "./dataSyncModel";

interface Props {
  connection: SavedConnection;
  database: string | null;
  schema: string;
  onClose: () => void;
}

/** Statements listed in the preview; the count says how many there are. */
const SHOWN = 100;

const OUTCOMES: Record<TableOutcome, () => string> = {
  applied: () => t("Applied"),
  rolled_back: () => t("Rolled back"),
  failed: () => t("Failed"),
  nothing: () => t("Nothing to do"),
};

/** The state of a table in the result: what was skipped and why, or how the run ended for it. */
function Status({ summary, result, deleteMissing }: { summary: TableSyncSummary; result: TableResult | undefined; deleteMissing: boolean }) {
  if (summary.skipped) return <span className="muted">{summary.skipped}</span>;
  if (result) return <span data-field="table-result">{`${OUTCOMES[result.outcome]()}${result.statements > 0 ? ` (${result.statements})` : ""}`}</span>;
  return <span className="muted">{changesOf(summary, deleteMissing) === 0 ? t("Same") : ""}</span>;
}

/** Synchronizes the data of a schema with another schema's of the same kind of database: the
 *  tables matched by name with what differs in each, those to synchronize ticked, the
 *  statements previewed and run in the order of the foreign keys in one transaction, and how
 *  each table ended. */
export function SchemaDataSyncDialog({ connection, database, schema, onClose }: Props) {
  const { targets, initial } = compareTargets(connection);
  const [target, setTarget] = useState<SavedConnection>(initial);
  const [schemas, setSchemas] = useState<SchemaMeta[]>([]);
  const [targetSchema, setTargetSchema] = useState("");
  const [deleteMissing, setDeleteMissing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [summaries, setSummaries] = useState<TableSyncSummary[] | null>(null);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [plan, setPlan] = useState<SchemaStatements | null>(null);
  const [applying, setApplying] = useState(false);
  const [results, setResults] = useState<TableResult[] | null>(null);
  const profiles = useCompareProfiles();
  const [active, setActive] = useState<CompareProfile | null>(null);
  /** The schema a picked profile wants on a target whose schemas are still to load, and whether to run. */
  const wanted = useRef<{ schema: string; run: boolean } | null>(null);
  const [autoRun, setAutoRun] = useState(0);
  const sameConnection = target.id === connection.id;
  const targetDatabase = sameConnection ? database : null;

  useEffect(() => {
    let current = true;
    setSchemas([]);
    setTargetSchema("");
    setSummaries(null);
    setPlan(null);
    setResults(null);
    setError(null);
    workbench()
      .sideSession(target, targetDatabase)
      .then(async (sid) => {
        if (sid === null || !current) return;
        const all = (await api.listSchemas(sid)).filter((s) => !(sameConnection && s.name === schema));
        if (!current) return;
        setSchemas(all);
        const want = wanted.current;
        wanted.current = null;
        if (want) return takeProfileSchema(all, want);
        setTargetSchema((all.find((s) => s.current) ?? all[0])?.name ?? "");
      })
      .catch((e) => current && setError(toCommandError(e).message));
    return () => {
      current = false;
    };
  }, [target.id]);

  /** Takes the schema of a picked profile from `all`, and runs when asked; says so when the target lost it. */
  function takeProfileSchema(all: SchemaMeta[], want: { schema: string; run: boolean }) {
    if (!all.some((s) => s.name === want.schema)) {
      setTargetSchema("");
      return setError(t("The schema {schema} is not in the target any more.", { schema: want.schema }));
    }
    setTargetSchema(want.schema);
    if (want.run) setAutoRun((n) => n + 1);
  }

  /** Fills the pickers from a saved sync, and runs it when asked. */
  function pick(profile: CompareProfile | null, run: boolean) {
    setActive(profile);
    if (!profile) return;
    const sides = resolve(profile, workbench().connections());
    if ("missing" in sides) return;
    setSummaries(null);
    setPlan(null);
    setResults(null);
    setError(null);
    setDeleteMissing(profile.data?.delete_missing ?? false);
    if (sides.target.id === target.id) return takeProfileSchema(schemas, { schema: profile.target.schema, run });
    wanted.current = { schema: profile.target.schema, run };
    setTarget(sides.target);
  }

  useEffect(() => {
    if (autoRun > 0) void compare();
  }, [autoRun]);

  /** Runs `work` with both sessions, showing its error. */
  async function withSessions<T>(work: (source: number, to: number) => Promise<T>): Promise<T | undefined> {
    setBusy(true);
    setError(null);
    try {
      const source = await workbench().sideSession(connection, database);
      const to = await workbench().sideSession(target, targetDatabase);
      if (source === null || to === null) return undefined;
      return await work(source, to);
    } catch (e) {
      setError(toCommandError(e).message);
      return undefined;
    } finally {
      setBusy(false);
    }
  }

  const options = { filter: null, delete_missing: deleteMissing };

  async function compare() {
    setSummaries(null);
    setPlan(null);
    setResults(null);
    const found = await withSessions((source, to) => api.compareSchemaData(source, schema, to, targetSchema, options));
    if (found === undefined) return;
    setSummaries(found);
    // A saved sync keeps the tables its user unticked unticked.
    setTicked(withoutExcluded(defaultTicked(found, deleteMissing), active?.excluded ?? []));
  }

  /** The statements of the ticked tables, or `undefined` when there are none to run. */
  async function load(): Promise<SchemaStatements | undefined> {
    if (summaries === null) return undefined;
    const tables = tickedTables(summaries, ticked);
    const found = await withSessions((source, to) => api.schemaDataStatements(source, schema, to, targetSchema, tables, options));
    if (found === undefined) return undefined;
    setPlan(found);
    setResults(null);
    return found;
  }

  async function apply() {
    const found = await load();
    if (found && found.statements.length > 0) setApplying(true);
  }

  function finished(outcome: SyncOutcome) {
    if (plan === null) return;
    const counts = plan.tables.map((table) => table.statements.length);
    const failed = outcome.ok ? "ok" : failedNumber(outcome.error);
    // An error that names no statement (the transaction did not start): every table is untouched.
    setResults(tableResults(plan.tables.map((table) => table.table), plan.owners, counts, failed));
  }

  const list = summaries ?? [];
  const sum = totals(list, ticked);
  const pickable = tickable(list);
  const nothingTicked = tickedTables(list, ticked).length === 0;

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="modal wide schema-data-sync" onKeyDown={(e) => e.key === "Escape" && !busy && !applying && onClose()}>
        <h2>{t("Sync the data of {schema} with…", { schema })}</h2>
        <p className="muted small">
          {t("Tables are matched by name and rows by their key. The tables ticked are made like the source's, in the order of their foreign keys, in one transaction.")}
        </p>
        <CompareProfilePicker
          profiles={profilesFor(profiles.all, "schema_data", sideOf(connection.id, database, schema))}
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
                setSummaries(null);
                setPlan(null);
                setResults(null);
              }}
            >
              {schemas.map((s) => (
                <option key={s.name}>{s.name}</option>
              ))}
            </select>
          </label>
        </div>
        <label className="check">
          <input
            type="checkbox"
            checked={deleteMissing}
            disabled={busy}
            data-field="delete-missing"
            onChange={(e) => {
              setDeleteMissing(e.target.checked);
              setSummaries(null);
              setPlan(null);
              setResults(null);
            }}
          />
          <span>{t("Delete rows missing from the source")}</span>
        </label>
        {summaries !== null && (
          <>
            <div className="row small">
              <button type="button" disabled={busy} onClick={() => setTicked(setAllTicked(list, true))}>
                {t("Select all")}
              </button>
              <button type="button" disabled={busy} onClick={() => setTicked(setAllTicked(list, false))}>
                {t("Select none")}
              </button>
              <span className="spacer" />
              <span className="muted" data-field="sync-totals">
                {plural(sum.tables, "{n} table ticked", "{n} tables ticked")}: {t("Only in source → inserted")} {sum.added} · {t("Changed → updated")} {sum.changed} ·{" "}
                {deleteMissing ? t("Only in target → deleted") : t("Only in target → kept")} {sum.removed}
                {sum.skipped > 0 && ` · ${plural(sum.skipped, "{n} table skipped", "{n} tables skipped")}`}
              </span>
            </div>
            <table className="grid-table data-sync-tables" data-field="sync-tables">
              <thead>
                <tr>
                  <th />
                  <th>{t("Table")}</th>
                  <th>{t("Same")}</th>
                  <th>{t("Only in source")}</th>
                  <th>{t("Changed")}</th>
                  <th>{t("Only in target")}</th>
                  <th>{t("Status")}</th>
                </tr>
              </thead>
              <tbody>
                {list.map((s) => (
                  <tr key={`${s.only_in ?? "both"}-${s.source}`} data-table={s.source} className={s.skipped ? "muted" : undefined}>
                    <td>
                      <input
                        type="checkbox"
                        data-field={`tick-${s.source}`}
                        checked={!s.skipped && ticked.has(s.source)}
                        disabled={busy || !!s.skipped}
                        onChange={(e) => {
                          const next = new Set(ticked);
                          if (e.target.checked) next.add(s.source);
                          else next.delete(s.source);
                          setTicked(next);
                          setPlan(null);
                          setResults(null);
                        }}
                      />
                    </td>
                    <td>{s.source}</td>
                    <td>{s.skipped ? "" : s.same}</td>
                    <td>{s.skipped ? "" : s.added}</td>
                    <td>{s.skipped ? "" : s.changed}</td>
                    <td>{s.skipped ? "" : s.removed}</td>
                    <td>
                      <Status summary={s} result={results?.find((r) => r.table === s.source)} deleteMissing={deleteMissing} />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {pickable.length === 0 && <div className="notice small">{t("No table can be synchronized.")}</div>}
          </>
        )}
        {plan !== null && (
          <>
            {plan.tables.flatMap((table) => table.warnings.map((w) => `${table.table}: ${w}`)).map((w) => (
              <div key={w} className="notice small">
                {w}
              </div>
            ))}
            <p className="muted small" data-field="plan-count">
              {plural(plan.statements.length, "{n} statement, in the order of the foreign keys", "{n} statements, in the order of the foreign keys")}
            </p>
            {plan.statements.length > 0 && (
              <pre className="sync-preview small" data-field="plan-sql">
                {plan.statements.slice(0, SHOWN).join(";\n")}
                {plan.statements.length > SHOWN ? `;\n-- ${t("…and {n} more.", { n: plan.statements.length - SHOWN })}` : ";"}
              </pre>
            )}
          </>
        )}
        {error && <div className="notice error small">{error}</div>}
        <div className="actions">
          <SaveCompareProfile
            active={active}
            all={profiles.all}
            disabled={busy || targetSchema === ""}
            save={profiles.save}
            onSaved={setActive}
            build={(name, id) => ({
              id: active?.id ?? id,
              name,
              kind: "schema_data",
              source: sideOf(connection.id, database, schema),
              target: sideOf(target.id, targetDatabase, targetSchema),
              output: null,
              // What differs and would be ticked, left unticked: the tables the user took out.
              excluded: unticked([...defaultTicked(list, deleteMissing)], ticked),
              data: { filter: "", target_filter: "", delete_missing: deleteMissing, key: [], mapping: {}, exclude: [] },
            })}
          />
          <span className="spacer" />
          <button type="button" disabled={busy} onClick={onClose}>
            {t("Close")}
          </button>
          {summaries !== null && (
            <>
              <button type="button" data-field="preview" disabled={busy || nothingTicked} onClick={() => void load()}>
                {t("Preview")}
              </button>
              <button type="button" data-field="apply" disabled={busy || nothingTicked} onClick={() => void apply()}>
                {t("Apply to target…")}
              </button>
            </>
          )}
          <button type="button" className="primary" data-field="compare" disabled={busy || targetSchema === ""} onClick={() => void compare()}>
            {busy ? t("Comparing…") : t("Compare")}
          </button>
        </div>
      </div>
      {applying && plan !== null && (
        <ApplySyncDialog
          connection={target}
          database={targetDatabase}
          title={t("Sync the data of {schema}", { schema: targetSchema })}
          statements={plan.statements}
          onFinished={finished}
          onClose={() => setApplying(false)}
        />
      )}
    </div>
  );
}
