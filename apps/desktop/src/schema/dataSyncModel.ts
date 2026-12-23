// The pure logic of the data synchronization dialogs (DataCompareDialog.tsx,
// SchemaDataSyncDialog.tsx, ApplySyncDialog.tsx): the key and column mapping a comparison is
// asked with, what a set of statements will do, the confirmation to type, and which tables of
// a schema are ticked. Types only from the app: the unit tests load this module without it.
import type { CompareOptions, TableSyncSummary } from "../api";

/** What the user chose for one table pair, every field as in the form. */
export interface TableChoices {
  filter: string;
  /** The filter for the target, when a mapping renames columns and it names them differently. */
  targetFilter: string;
  deleteMissing: boolean;
  /** The source columns the rows are matched by; empty for the primary key. */
  key: string[];
  /** Source column -> target column, where the target names it differently; "" is no match. */
  mapping: Record<string, string>;
  exclude: string[];
}

export const emptyChoices = (): TableChoices => ({ filter: "", targetFilter: "", deleteMissing: false, key: [], mapping: {}, exclude: [] });

/** A name as people compare it: `userId`, `user_id` and `USER ID` are the same. */
const loose = (name: string) => name.toLowerCase().replace(/[^a-z0-9]/g, "");

/** The columns of the source the target has no column of the same name for. */
export function unmatchedColumns(source: string[], target: string[]): string[] {
  return source.filter((c) => !target.includes(c));
}

/** Whether the target names columns differently, so the mapping editor is worth showing. */
export function needsMapping(source: string[], target: string[]): boolean {
  return unmatchedColumns(source, target).length > 0;
}

/** The mapping to start from: each source column the target lacks, matched with the target
 *  column that is no source column's namesake and reads the same apart from case and
 *  punctuation. */
export function suggestMapping(source: string[], target: string[]): Record<string, string> {
  const free = target.filter((t) => !source.includes(t));
  const mapping: Record<string, string> = {};
  for (const column of unmatchedColumns(source, target)) {
    const match = free.find((t) => loose(t) === loose(column) && !Object.values(mapping).includes(t));
    if (match) mapping[column] = match;
  }
  return mapping;
}

/** The target column a source column goes to: the mapped one, else the namesake, else none. */
export function targetOf(column: string, mapping: Record<string, string>, target: string[]): string {
  const mapped = mapping[column];
  if (mapped !== undefined) return mapped;
  return target.includes(column) ? column : "";
}

/** What is wrong with the choices, or `null`: a key column left out, two columns going to the
 *  same target column, a mapping to a column the target lacks. */
export function choicesProblem(choices: TableChoices, source: string[], target: string[]): string | null {
  const keyed = choices.key.find((k) => choices.exclude.includes(k));
  if (keyed) return `key:${keyed}`;
  const used = new Map<string, string>();
  for (const column of source) {
    if (choices.exclude.includes(column)) continue;
    const to = targetOf(column, choices.mapping, target);
    if (to === "") continue;
    if (!target.includes(to)) return `missing:${to}`;
    const other = used.get(to);
    if (other !== undefined) return `twice:${to}`;
    used.set(to, column);
  }
  const unkeyed = choices.key.find((k) => targetOf(k, choices.mapping, target) === "");
  return unkeyed ? `nokey:${unkeyed}` : null;
}

/** The options of the comparison for `choices`: the mapping holds only the columns the target
 *  names differently, and what the user left out, or matched with no column, is left out. */
export function compareOptions(choices: TableChoices, source: string[]): CompareOptions {
  const column_map = Object.entries(choices.mapping)
    .filter(([from, to]) => source.includes(from) && to !== "" && to !== from)
    .map(([from, to]): [string, string] => [from, to]);
  // "(none)" for a column means it is not written: left to the backend it would match by name.
  const unmatched = Object.entries(choices.mapping)
    .filter(([from, to]) => source.includes(from) && to === "")
    .map(([from]) => from);
  const exclude = [...choices.exclude, ...unmatched.filter((c) => !choices.exclude.includes(c))];
  return {
    filter: choices.filter.trim() === "" ? null : choices.filter.trim(),
    // Only a mapping that renames columns gives the target a filter of its own.
    target_filter: column_map.length > 0 ? choices.targetFilter.trim() : null,
    delete_missing: choices.deleteMissing,
    key: choices.key.length > 0 ? choices.key : null,
    column_map: column_map.length > 0 ? column_map : null,
    exclude,
  };
}

/** `list` with `item` in or out. */
export function toggled<T>(list: readonly T[], item: T, on: boolean): T[] {
  const without = list.filter((x) => x !== item);
  return on ? [...without, item] : without;
}

export type Verb = "insert" | "update" | "delete" | "other";

/** What a generated statement does, from its first word. */
export function verbOf(sql: string): Verb {
  const word = /^\s*(\w+)/.exec(sql)?.[1]?.toUpperCase();
  if (word === "INSERT") return "insert";
  if (word === "UPDATE") return "update";
  if (word === "DELETE") return "delete";
  return "other";
}

export interface StatementCounts {
  insert: number;
  update: number;
  delete: number;
  other: number;
  total: number;
}

/** How many statements of each kind. */
export function countStatements(statements: string[]): StatementCounts {
  const counts: StatementCounts = { insert: 0, update: 0, delete: 0, other: 0, total: statements.length };
  for (const s of statements) counts[verbOf(s)] += 1;
  return counts;
}

/** What is typed to confirm statements that delete rows. */
export const CONFIRM_WORD = "DELETE";

/** Whether the confirmation is asked: when the statements delete rows. */
export const needsTypedConfirmation = (counts: StatementCounts): boolean => counts.delete > 0;

/** Whether what is typed confirms the statements: nothing to type unless they delete. */
export function confirmed(counts: StatementCounts, typed: string): boolean {
  return !needsTypedConfirmation(counts) || typed.trim() === CONFIRM_WORD;
}

/** The statements that fail the script, for the dialog: the number in the error is of the
 *  whole list. */
export function failedNumber(message: string): number | null {
  const n = /Statement (\d+) of \d+ failed/.exec(message)?.[1];
  return n === undefined ? null : Number(n);
}

/** How many rows a summary says the sync changes. */
export const changesOf = (s: TableSyncSummary, deleteMissing: boolean): number =>
  s.skipped ? 0 : s.added + s.changed + (deleteMissing ? s.removed : 0);

/** The tables ticked when a result arrives: those that differ and can be synchronized. */
export function defaultTicked(summaries: TableSyncSummary[], deleteMissing: boolean): Set<string> {
  return new Set(summaries.filter((s) => changesOf(s, deleteMissing) > 0).map((s) => s.source));
}

/** The tables of the result that can be ticked: compared, not skipped. */
export const tickable = (summaries: TableSyncSummary[]): TableSyncSummary[] => summaries.filter((s) => !s.skipped);

/** The tables ticked, in the order of `summaries` (foreign key order); skipped tables never. */
export function tickedTables(summaries: TableSyncSummary[], ticked: ReadonlySet<string>): string[] {
  return tickable(summaries)
    .filter((s) => ticked.has(s.source))
    .map((s) => s.source);
}

/** All the tickable tables ticked, or none. */
export function setAllTicked(summaries: TableSyncSummary[], on: boolean): Set<string> {
  return on ? new Set(tickable(summaries).map((s) => s.source)) : new Set();
}

export interface Totals {
  tables: number;
  same: number;
  added: number;
  changed: number;
  removed: number;
  skipped: number;
}

/** The counts of the ticked tables, and how many tables the result skips. */
export function totals(summaries: TableSyncSummary[], ticked: ReadonlySet<string>): Totals {
  const sum: Totals = { tables: 0, same: 0, added: 0, changed: 0, removed: 0, skipped: summaries.filter((s) => s.skipped).length };
  for (const s of summaries) {
    if (s.skipped || !ticked.has(s.source)) continue;
    sum.tables += 1;
    sum.same += s.same;
    sum.added += s.added;
    sum.changed += s.changed;
    sum.removed += s.removed;
  }
  return sum;
}

export type TableOutcome = "applied" | "rolled_back" | "failed" | "nothing";

export interface TableResult {
  table: string;
  outcome: TableOutcome;
  /** The statements of the table (those that ran, when it applied). */
  statements: number;
}

/** The result of each table after the run. The statements ran in one transaction: they all
 *  applied, or none did and the table of statement `failed` (from 1) is the one that failed. */
export function tableResults(tables: string[], owners: number[], counts: number[], failed: number | null | "ok"): TableResult[] {
  const culprit = failed === "ok" || failed === null ? -1 : (owners[failed - 1] ?? -1);
  return tables.map((table, i) => {
    const statements = counts[i] ?? 0;
    if (statements === 0) return { table, outcome: "nothing", statements };
    if (failed === "ok") return { table, outcome: "applied", statements };
    return { table, outcome: i === culprit ? "failed" : "rolled_back", statements };
  });
}
