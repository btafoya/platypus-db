import { useState } from "react";
import { api, type SavedConnection, type StatementSpan, toCommandError } from "../api";
import { workbench } from "../workbench";
import { t, plural } from "../i18n";
import { check, type GuardRequest, type CheckedStatement } from "../guards/guards";
import { GuardDialog } from "../guards/GuardDialog";
import { CONFIRM_WORD, confirmed, countStatements, needsTypedConfirmation } from "./dataSyncModel";
import { isProduction } from "../connections";

/** How a run ended, for the dialog that opened this one. */
export type SyncOutcome = { ok: true; done: number; warning?: string } | { ok: false; error: string };

interface Props {
  /** The target: the connection the statements run on. */
  connection: SavedConnection;
  database: string | null;
  title: string;
  statements: string[];
  /** Runs once the run has ended, with its outcome; the dialog stays open to show it. */
  onFinished?: (outcome: SyncOutcome) => void;
  onClose: () => void;
}

/** The statements as the guards judge them: each with its span from the SQL analyzer. */
async function checked(connection: SavedConnection, statements: string[]): Promise<CheckedStatement[]> {
  // What the analyzer cannot tell is a change: asked about as one.
  const unknown = (sql: string): StatementSpan => ({ start: 0, end: sql.length, read_only: false, kind: "dml", unfiltered: [], parameters: [] });
  const analysis = await api.analyzeSql(`${statements.join(";\n")};\n`, connection.driver, 0);
  if (analysis.statements.length === statements.length) {
    return statements.map((sql, i) => ({ sql, span: analysis.statements[i] ?? unknown(sql) }));
  }
  // A statement the analyzer splits differently: judged one by one.
  return Promise.all(statements.map(async (sql) => ({ sql, span: (await api.analyzeSql(sql, connection.driver, 0)).statements[0] ?? unknown(sql) })));
}

/** Asks before data statements run on the target, then runs them in one transaction: the
 *  count of each kind, the production and read-only notices, the word to type when rows are
 *  deleted, the guards of the SQL editor, and the outcome. Nothing stays applied on an error. */
export function ApplySyncDialog({ connection, database, title, statements, onFinished, onClose }: Props) {
  const counts = countStatements(statements);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [guard, setGuard] = useState<{ request: GuardRequest; resolve: (run: boolean) => void } | null>(null);
  const [outcome, setOutcome] = useState<SyncOutcome | null>(null);
  const readOnly = connection.read_only;
  const ready = !busy && outcome === null && !readOnly && statements.length > 0 && confirmed(counts, typed);

  async function apply() {
    if (!ready) return;
    setBusy(true);
    let result: SyncOutcome;
    try {
      const sid = await workbench().sideSession(connection, database);
      if (sid === null) return;
      const request = await check(connection, await checked(connection, statements), async () => sid);
      if (request && !(await new Promise<boolean>((resolve) => setGuard({ request, resolve })))) return;
      const applied = await api.applyDataSync(sid, statements, true);
      result = { ok: true, done: applied.done, warning: applied.warning ?? undefined };
    } catch (e) {
      result = { ok: false, error: toCommandError(e).message };
    } finally {
      setBusy(false);
    }
    setOutcome(result);
    onFinished?.(result);
  }

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="modal wide apply-sync" onKeyDown={(e) => e.key === "Escape" && !busy && !guard && onClose()}>
        <h2>{title}</h2>
        <p className="small" data-field="sync-counts">
          {plural(counts.total, "{n} statement will run on {name} in one transaction.", "{n} statements will run on {name} in one transaction.", { name: connection.name })}{" "}
          {t("Inserts")}: {counts.insert} · {t("Updates")}: {counts.update} · {t("Deletes")}: {counts.delete}
        </p>
        <p className="muted small">{t("If one statement fails, nothing is changed.")}</p>
        {isProduction(connection) && <div className="notice warn small">{t("This is a production connection: check the statements before applying.")}</div>}
        {readOnly && <div className="notice error small">{t("{name} is read-only: nothing that may change it runs there", { name: connection.name })}</div>}
        {outcome === null && needsTypedConfirmation(counts) && (
          <label className="field">
            <span>{plural(counts.delete, "{n} statement deletes rows. Type {word} to confirm", "{n} statements delete rows. Type {word} to confirm", { word: CONFIRM_WORD })}</span>
            <input autoFocus value={typed} data-field="confirm" autoComplete="off" spellCheck={false} disabled={busy} onChange={(e) => setTyped(e.target.value)} />
          </label>
        )}
        {outcome?.ok === true && (
          <div className="notice small" data-field="sync-result">
            {plural(outcome.done, "Applied {n} statement.", "Applied {n} statements.")}
          </div>
        )}
        {outcome?.ok === true && outcome.warning && (
          <div className="notice warn small" data-field="sync-warning">
            {outcome.warning}
          </div>
        )}
        {outcome?.ok === false && (
          <div className="notice error small" data-field="sync-error">
            {outcome.error}
          </div>
        )}
        <div className="actions">
          <span className="spacer" />
          <button type="button" disabled={busy} onClick={onClose}>
            {outcome === null ? t("Cancel") : t("Close")}
          </button>
          {outcome === null && (
            <button type="button" className="primary danger" data-field="apply-sync" disabled={!ready} onClick={() => void apply()}>
              {busy ? t("Applying…") : t("Apply")}
            </button>
          )}
        </div>
      </div>
      {guard && (
        <GuardDialog
          request={guard.request}
          onAnswer={(run) => {
            guard.resolve(run);
            setGuard(null);
          }}
        />
      )}
    </div>
  );
}
