import { useEffect, useRef, useState } from "react";
import { api, type SavedConnection, type SchemaChanges, type SchemaMeta, toCommandError } from "../api";
import { workbench } from "../workbench";
import { t } from "../i18n";
import { compareTargets } from "./script";
import { type CompareSides, CompareResult } from "./CompareResult";
import type { Output } from "./compareExport";

interface Props {
  connection: SavedConnection;
  database: string | null;
  schema: string;
  onClose: () => void;
}

/** Compares a schema with another one of the same kind of database, here or on another
 *  connection, in two steps: the pick of the target, then the differences (tables, views,
 *  sequences, routines, triggers) to tick, with the script of the ticked ones, which is
 *  opened in the SQL editor of the target, saved as a migration or applied from the dialog. */
export function CompareDialog({ connection, database, schema, onClose }: Props) {
  const { targets, initial } = compareTargets(connection);
  const [target, setTarget] = useState<SavedConnection>(initial);
  const [schemas, setSchemas] = useState<SchemaMeta[]>([]);
  const [targetSchema, setTargetSchema] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [same, setSame] = useState(false);
  const [output, setOutput] = useState<Output>("editor");
  const [result, setResult] = useState<{ found: SchemaChanges; sessions: { source: number; target: number } } | null>(null);
  /** The dialog was closed while the comparison ran: its result is dropped. */
  const cancelled = useRef(false);
  const close = () => {
    cancelled.current = true;
    onClose();
  };
  const sameConnection = target.id === connection.id;
  const targetDatabase = sameConnection ? database : null;

  useEffect(() => {
    // The schemas of a target left before they came must not replace the new target's.
    let current = true;
    setSchemas([]);
    // Nor its schema or error stay: Compare waits for a schema of this target.
    setTargetSchema("");
    setError(null);
    setSame(false);
    workbench()
      .sideSession(target, targetDatabase)
      .then(async (sid) => {
        if (sid === null || !current) return;
        const all = (await api.listSchemas(sid)).filter((s) => !sameConnection || s.name !== schema);
        if (!current) return;
        setSchemas(all);
        // On the same connection no schema is taken for the user: the current one would be
        // made like this one, its other tables dropped.
        setTargetSchema(sameConnection ? "" : ((all.find((s) => s.name === schema) ?? all.find((s) => s.current) ?? all[0])?.name ?? ""));
      })
      .catch((e) => current && setError(toCommandError(e).message));
    return () => {
      current = false;
    };
  }, [target.id]);

  async function compare() {
    setBusy(true);
    setError(null);
    setSame(false);
    try {
      const source = await workbench().sideSession(connection, database);
      const to = await workbench().sideSession(target, targetDatabase);
      if (source === null || to === null) return;
      const found = await api.compareSchemaChanges(source, schema, to, targetSchema);
      // Cancelled while it worked: the dialog is gone, the result is not wanted.
      if (cancelled.current) return;
      // A difference the comparison leaves to the user (its warnings) still is one.
      if (found.changes.length === 0 && found.warnings.length === 0) return setSame(true);
      setResult({ found, sessions: { source, target: to } });
    } catch (e) {
      setError(toCommandError(e).message);
    } finally {
      setBusy(false);
    }
  }

  if (result) {
    const sides: CompareSides = { connection, database, schema, target, targetDatabase, targetSchema, sessions: result.sessions };
    return (
      <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
        <div className="modal schema-compare result" onKeyDown={(e) => e.key === "Escape" && !(e.target instanceof HTMLInputElement) && close()}>
          <h2>{t("{target} compared with {source}", { target: `${target.name} · ${targetSchema}`, source: `${connection.name} · ${schema}` })}</h2>
          <CompareResult
            sides={sides}
            result={result.found}
            output={output}
            onOutput={setOutput}
            onBack={() => setResult(null)}
            onClose={close}
            onAgain={() => {
              setResult(null);
              void compare();
            }}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal schema-compare" onKeyDown={(e) => e.key === "Escape" && close()}>
        <h2>{t("Compare {connection} · {schema} with…", { connection: connection.name, schema })}</h2>
        <p className="muted small">
          {t("Lists what differs between the target schema and {schema}: tables, views, sequences, routines and triggers. Tick what to change, then open the script in the SQL editor of the target, save it as a migration or apply it.", { schema })}
        </p>
        <div className="row">
          <label className="field grow">
            <span>{t("Connection")}</span>
            <select value={target.id} disabled={busy} onChange={(e) => setTarget(targets.find((c) => c.id === e.target.value) ?? connection)}>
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
                setTargetSchema(e.target.value);
                setSame(false);
              }}
            >
              {targetSchema === "" && schemas.length > 0 && (
                <option value="" disabled>
                  {t("Choose a schema")}
                </option>
              )}
              {schemas.map((s) => (
                <option key={s.name}>{s.name}</option>
              ))}
            </select>
          </label>
        </div>
        <label className="field">
          <span>{t("Output")}</span>
          <select value={output} disabled={busy} onChange={(e) => setOutput(e.target.value as Output)}>
            <option value="editor">{t("SQL editor")}</option>
            <option value="flyway">{t("Flyway migration…")}</option>
            <option value="liquibase">{t("Liquibase changelog…")}</option>
          </select>
        </label>
        {same && <div className="notice small">{t("The schemas have the same objects: there is nothing to change.")}</div>}
        {error && <div className="notice error small">{error}</div>}
        <div className="actions">
          <span className="spacer" />
          <button type="button" onClick={close}>
            {t("Cancel")}
          </button>
          <button type="button" className="primary" disabled={busy || !targetSchema} onClick={() => void compare()}>
            {busy ? t("Comparing…") : t("Compare")}
          </button>
        </div>
      </div>
    </div>
  );
}
