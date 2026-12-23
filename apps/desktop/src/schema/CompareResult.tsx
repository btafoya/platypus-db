import { createElement, useEffect, useMemo, useRef, useState } from "react";
import { api, type CompareProfile, type ObjectChange, type SavedConnection, type SchemaChanges, type TableScript, toCommandError } from "../api";
import { needsProductionConfirm } from "../guards/guards";
import { t } from "../i18n";
import { requestNavigatorRefresh } from "../navigatorEvents";
import { toast } from "../ui/toast";
import { workbench } from "../workbench";
import {
  type ChangeGroup,
  changeCounts,
  countDrops,
  defaultSelection,
  groupChanges,
  hasDifferences,
  lineDiff,
  needsTypedConfirm,
  schemaConfirmed,
  selectedIds,
  setAll,
  tickState,
} from "./compareModel";
import { type Output, writeChangelog } from "./compareExport";
import { SchedulesDialog } from "../admin/SchedulesDialog";
import { commentHeader } from "./script";
import { SaveCompareProfile, type useCompareProfiles } from "./CompareProfileBar";
import { sideOf, unticked, withoutExcluded } from "./compareProfilesModel";
import { scriptSummary } from "./scriptSummary";
import { translateWarning } from "./warnings";

export interface CompareSides {
  connection: SavedConnection;
  database: string | null;
  schema: string;
  target: SavedConnection;
  targetDatabase: string | null;
  targetSchema: string;
  /** The sessions the comparison ran on. */
  sessions: { source: number; target: number };
}

interface Props {
  sides: CompareSides;
  result: SchemaChanges;
  /** The saved comparisons, and the one this result came from (its exclusions start unticked). */
  profiles: ReturnType<typeof useCompareProfiles>;
  active: CompareProfile | null;
  onActive: (profile: CompareProfile) => void;
  output: Output;
  onOutput: (output: Output) => void;
  /** Whether the comparison detected renamed columns: the script and a saved profile follow it. */
  detectRenames: boolean;
  onBack: () => void;
  onClose: () => void;
  /** Compares again: after the script was applied. */
  onAgain: () => void;
}

const KIND_LABELS: Record<ObjectChange["kind"], () => string> = {
  table: () => t("Tables"),
  view: () => t("Views"),
  materialized_view: () => t("Materialized views"),
  sequence: () => t("Sequences"),
  function: () => t("Functions"),
  procedure: () => t("Procedures"),
  trigger: () => t("Triggers"),
};

const CHANGE_LABELS: Record<ObjectChange["change"], () => string> = {
  new: () => t("New"),
  changed: () => t("Changed"),
  gone: () => t("Only in target"),
};

/** The script of the ticked rows, as the preview shows it. */
type Preview = { state: "empty" } | { state: "loading" } | { state: "error"; message: string } | { state: "ready"; script: TableScript; sql: string };

const statementCount = (s: TableScript) => s.before.length + s.statements.length + s.after.length;

/** A checkbox that shows a mix of ticked and unticked rows. */
function GroupCheck({ state, label, onChange }: { state: "all" | "some" | "none"; label: string; onChange: (on: boolean) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state === "some";
  }, [state]);
  return <input ref={ref} type="checkbox" aria-label={label} checked={state === "all"} onChange={(e) => onChange(e.target.checked)} />;
}

/** The two definitions of the row picked, line by line, the source on the left. */
function Definitions({ change, sides }: { change: ObjectChange | null; sides: CompareSides }) {
  const rows = useMemo(() => (change ? lineDiff(change.source, change.target) : []), [change]);
  if (!change) return <div className="compare-defs muted small">{t("Pick a difference to see its definitions.")}</div>;
  return (
    <div className="compare-defs">
      <div className="compare-defs-grid">
        <div className="compare-defs-head">
          {t("Source")} · {sides.connection.name} · {sides.schema}
        </div>
        <div className="compare-defs-head">
          {t("Target")} · {sides.target.name} · {sides.targetSchema}
        </div>
        {change.source === null && <div className="compare-defs-note">{t("Not in the source")}</div>}
        {change.target === null && <div className="compare-defs-note right">{t("Not in the target")}</div>}
        {rows.map((r, i) => (
          <DefinitionRow key={i} left={r.left} right={r.right} kind={r.kind} />
        ))}
        {rows.length > 0 && !hasDifferences(rows) && <div className="compare-defs-note span">{t("The definitions are the same apart from spacing.")}</div>}
      </div>
    </div>
  );
}

function DefinitionRow({ left, right, kind }: { left: string | null; right: string | null; kind: string }) {
  return (
    <>
      <div className={`compare-line left ${kind}`}>{left ?? " "}</div>
      <div className={`compare-line right ${kind}`}>{right ?? " "}</div>
    </>
  );
}

/** The list of differences: a group per kind of object, a checkbox per row. */
function ChangeList(props: {
  groups: ChangeGroup[];
  selected: ReadonlySet<string>;
  active: string | null;
  onActive: (id: string) => void;
  onSelected: (next: Set<string>) => void;
}) {
  const { groups, selected, active, onActive, onSelected } = props;
  if (groups.length === 0) return <div className="muted small compare-empty">{t("No difference matches the filter.")}</div>;
  return (
    <ul className="compare-groups">
      {groups.map((g) => (
        <li key={g.kind} className="compare-group" data-kind={g.kind}>
          <div className="compare-group-head">
            <GroupCheck state={tickState(selected, g.items)} label={KIND_LABELS[g.kind]()} onChange={(on) => onSelected(setAll(selected, g.items, on))} />
            <span>{KIND_LABELS[g.kind]()}</span>
            <span className="muted">{g.items.length}</span>
          </div>
          <ul>
            {g.items.map((c) => (
              <li key={c.id} className={`compare-row${active === c.id ? " active" : ""}`} data-id={c.id} onClick={() => onActive(c.id)}>
                <input
                  type="checkbox"
                  aria-label={c.name}
                  checked={selected.has(c.id)}
                  onClick={(e) => e.stopPropagation()}
                  onChange={(e) => onSelected(setAll(selected, [c], e.target.checked))}
                />
                <span className="compare-name">{c.parent ? `${c.parent}.${c.name}` : c.name}</span>
                <span className={`compare-badge ${c.change}`}>{CHANGE_LABELS[c.change]()}</span>
              </li>
            ))}
          </ul>
        </li>
      ))}
    </ul>
  );
}

/** The result of a comparison: the differences to tick, their definitions side by side, the
 *  script of the ticked ones, and what to do with it: open it, save it or apply it. */
export function CompareResult({ sides, result, profiles, active: profile, onActive, output, onOutput, detectRenames, onBack, onClose, onAgain }: Props) {
  const { connection, schema, target, targetSchema, sessions } = sides;
  const [selected, setSelected] = useState(() => withoutExcluded(defaultSelection(result.changes), profile?.excluded ?? []));
  const [filter, setFilter] = useState("");
  const [activeId, setActiveId] = useState<string | null>(result.changes[0]?.id ?? null);
  const [preview, setPreview] = useState<Preview>({ state: "empty" });
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [typed, setTyped] = useState("");
  const [running, setRunning] = useState(false);
  const [applied, setApplied] = useState<number | null>(null);
  const ids = useMemo(() => selectedIds(result.changes, selected), [result.changes, selected]);
  const groups = useMemo(() => groupChanges(result.changes, filter), [result.changes, filter]);
  const active = result.changes.find((c) => c.id === activeId) ?? null;
  const counts = changeCounts(result.changes);
  const production = needsProductionConfirm(target);

  useEffect(() => {
    // The script follows the ticks, a moment after the last one.
    if (ids.length === 0) return setPreview({ state: "empty" });
    let current = true;
    setPreview({ state: "loading" });
    const timer = setTimeout(() => {
      api
        .schemaScript(sessions.source, schema, sessions.target, targetSchema, ids, detectRenames)
        .then(({ script, sql }) => current && setPreview({ state: "ready", script, sql }))
        .catch((e) => current && setPreview({ state: "error", message: toCommandError(e).message }));
    }, 250);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [ids.join("\n")]);

  const ready = preview.state === "ready" && statementCount(preview.script) > 0 ? preview : null;
  const drops = ready ? countDrops([...ready.script.before, ...ready.script.statements, ...ready.script.after]) : 0;
  const readOnlyReason = target.read_only ? t("{connection} is read-only: the script cannot be applied.", { connection: target.name }) : null;
  const warnings = [...result.warnings, ...(preview.state === "ready" ? preview.script.warnings : [])];
  const typedNeeded = ready ? needsTypedConfirm([...ready.script.before, ...ready.script.statements, ...ready.script.after], production) : false;

  async function open() {
    if (!ready) return;
    setError(null);
    try {
      const sum = scriptSummary(ready.script.statements);
      const summary = t("{created} created, {altered} altered, {dropped} dropped", sum);
      const dropNote = sum.drops > 0 ? t("{n} statements drop something: check them before running.", { n: sum.drops }) : null;
      toast([summary, dropNote].filter(Boolean).join(" · "), dropNote ? "info" : "ok");
      if (output !== "editor") {
        if (await writeChangelog(connection.driver, ready.script, output, schema, targetSchema)) onClose();
        return;
      }
      const head = commentHeader(
        t("Makes {target} like {source}", { target: `${target.name} · ${targetSchema}`, source: `${connection.name} · ${schema}` }),
        [summary, ...(dropNote ? [dropNote] : []), ...ready.script.warnings.map(translateWarning)],
      );
      const title = t("{target} — compared with {source}", { target: target.name, source: `${connection.name} · ${schema}` });
      workbench().openTab("query", target.id, { sql: `${head}${ready.sql}`, database: sides.targetDatabase, title });
      onClose();
    } catch (e) {
      setError(toCommandError(e).message);
    }
  }

  async function apply() {
    if (!ready) return;
    setRunning(true);
    setError(null);
    try {
      // The error names the statement that failed and those that ran before it.
      await api.applyTableScript(sessions.target, ready.script, true);
      setApplied(statementCount(ready.script));
      setConfirming(false);
      requestNavigatorRefresh({ connectionId: target.id, database: sides.targetDatabase, schema: targetSchema });
    } catch (e) {
      setError(toCommandError(e).message);
      setConfirming(false);
    } finally {
      setRunning(false);
    }
  }

  if (applied !== null) {
    return (
      <>
        <div className="notice ok compare-applied">{t("Applied {n} statements to {target}.", { n: applied, target: `${target.name} · ${targetSchema}` })}</div>
        <div className="actions">
          <span className="spacer" />
          <button type="button" onClick={onClose}>
            {t("Close")}
          </button>
          <button type="button" className="primary" onClick={onAgain}>
            {t("Compare again")}
          </button>
        </div>
      </>
    );
  }

  return (
    <>
      <div className="compare-summary small">
        <span className="compare-badge new">{t("{n} new", { n: counts.new })}</span>
        <span className="compare-badge changed">{t("{n} changed", { n: counts.changed })}</span>
        <span className="compare-badge gone">{t("{n} only in target", { n: counts.gone })}</span>
        <span className="muted">{t("{n} of {total} ticked", { n: ids.length, total: result.changes.length })}</span>
      </div>
      <div className="compare-body">
        <div className="compare-side">
          <input className="compare-filter" placeholder={t("Filter differences")} aria-label={t("Filter differences")} value={filter} onChange={(e) => setFilter(e.target.value)} />
          <div className="compare-tools small">
            <button type="button" onClick={() => setSelected(setAll(selected, result.changes, true))}>
              {t("Select all")}
            </button>
            <button type="button" onClick={() => setSelected(new Set())}>
              {t("Select none")}
            </button>
          </div>
          <ChangeList groups={groups} selected={selected} active={activeId} onActive={setActiveId} onSelected={setSelected} />
        </div>
        <div className="compare-main">
          <Definitions change={active} sides={sides} />
          <div className="compare-preview">
            {preview.state === "empty" && <div className="muted small">{t("Tick a difference to see the script.")}</div>}
            {preview.state === "loading" && <div className="muted small">{t("Building the script…")}</div>}
            {preview.state === "error" && <div className="notice error small">{preview.message}</div>}
            {preview.state === "ready" && <pre className="sql-preview compare-sql">{preview.sql || t("Nothing to run for these differences.")}</pre>}
          </div>
        </div>
      </div>
      {drops > 0 && <div className="notice warn small compare-drops">{t("{n} statements drop something: check them before running.", { n: drops })}</div>}
      {warnings.length > 0 && (
        <ul className="compare-warnings small">
          {warnings.map((w, i) => (
            <li key={i}>{translateWarning(w)}</li>
          ))}
        </ul>
      )}
      {error && <div className="notice error small compare-error">{error}</div>}
      {confirming && ready && (
        <div className="notice warn compare-confirm">
          <div>{t("Apply {n} statements to {target}?", { n: statementCount(ready.script), target: `${target.name} · ${targetSchema}` })}</div>
          {production && <div>{t("{connection} is a production connection.", { connection: target.name })}</div>}
          {drops > 0 && <div>{t("{n} statements drop something. It cannot be undone.", { n: drops })}</div>}
          {typedNeeded && (
            <label className="field">
              <span>{t("Type {name} to confirm", { name: targetSchema })}</span>
              <input autoFocus value={typed} autoComplete="off" data-field="confirm" onChange={(e) => setTyped(e.target.value)} />
            </label>
          )}
          <div className="actions">
            <span className="spacer" />
            <button type="button" disabled={running} onClick={() => setConfirming(false)}>
              {t("Cancel")}
            </button>
            <button type="button" className="primary danger" data-action="confirm-apply" disabled={running || (typedNeeded && !schemaConfirmed(typed, targetSchema))} onClick={() => void apply()}>
              {running ? t("Applying…") : t("Apply")}
            </button>
          </div>
        </div>
      )}
      <div className="actions">
        <button type="button" disabled={running} onClick={onBack}>
          {t("Back")}
        </button>
        <SaveCompareProfile
          active={profile}
          all={profiles.all}
          disabled={running}
          save={profiles.save}
          onSaved={onActive}
          build={(name, id) => ({
            id: profile?.id ?? id,
            name,
            kind: "schema",
            source: sideOf(connection.id, sides.database, schema),
            target: sideOf(target.id, sides.targetDatabase, targetSchema),
            output,
            detect_renames: detectRenames,
            excluded: unticked(result.changes.map((c) => c.id), selected),
            data: null,
          })}
        />
        {profile && (
          <button
            type="button"
            data-field="schedule-profile"
            disabled={running}
            onClick={() => workbench().openDialog((close) => createElement(SchedulesDialog, { compareId: profile.id, onClose: close }))}
          >
            {t("Schedule…")}
          </button>
        )}
        <span className="spacer" />
        {readOnlyReason && <span className="muted small compare-readonly">{readOnlyReason}</span>}
        <select aria-label={t("Output")} value={output} disabled={running} onChange={(e) => onOutput(e.target.value as Output)}>
          <option value="editor">{t("SQL editor")}</option>
          <option value="flyway">{t("Flyway migration…")}</option>
          <option value="liquibase">{t("Liquibase changelog…")}</option>
        </select>
        <button type="button" disabled={running || !ready} onClick={() => void open()}>
          {output === "editor" ? t("Open in editor") : t("Save migration…")}
        </button>
        <button
          type="button"
          className="primary"
          disabled={running || !ready || confirming || target.read_only}
          title={readOnlyReason ?? undefined}
          onClick={() => {
            setTyped("");
            setError(null);
            setConfirming(true);
          }}
        >
          {t("Apply to target…")}
        </button>
        <button type="button" disabled={running} onClick={onClose}>
          {t("Cancel")}
        </button>
      </div>
    </>
  );
}
