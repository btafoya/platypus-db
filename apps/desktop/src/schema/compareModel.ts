// The pure logic of the schema comparison dialog (CompareDialog.tsx): the differences grouped
// by kind of object, which ones are ticked, and the line diff of two definitions.
import type { ObjectChange } from "../api";

/** The kinds the comparison lists, in the order of the groups. */
export const KIND_ORDER: ObjectChange["kind"][] = ["table", "view", "materialized_view", "sequence", "function", "procedure", "trigger"];

export interface ChangeGroup {
  kind: ObjectChange["kind"];
  items: ObjectChange[];
}

/** What the filter text is matched against: the name, the table of a trigger and the kind. */
function haystack(c: ObjectChange): string {
  return [c.name, c.parent ?? "", c.kind.replace("_", " ")].join(" ").toLowerCase();
}

/** The differences matching `filter`, grouped by kind (empty groups left out), by name inside. */
export function groupChanges(changes: ObjectChange[], filter = ""): ChangeGroup[] {
  const needle = filter.trim().toLowerCase();
  const shown = needle ? changes.filter((c) => haystack(c).includes(needle)) : changes;
  const groups = KIND_ORDER.map((kind) => ({
    kind,
    items: shown.filter((c) => c.kind === kind).sort((a, b) => (a.parent ?? "").localeCompare(b.parent ?? "") || a.name.localeCompare(b.name)),
  }));
  return groups.filter((g) => g.items.length > 0);
}

/** The ticks a result starts with: what is new or changed, not what a script would drop. */
export function defaultSelection(changes: ObjectChange[]): Set<string> {
  return new Set(changes.filter((c) => c.change !== "gone").map((c) => c.id));
}

/** The ids ticked, in the order of `changes`; ids no longer in the result are dropped. */
export function selectedIds(changes: ObjectChange[], selected: ReadonlySet<string>): string[] {
  return changes.filter((c) => selected.has(c.id)).map((c) => c.id);
}

/** `selected` with the `items` all ticked or all unticked. */
export function setAll(selected: ReadonlySet<string>, items: ObjectChange[], on: boolean): Set<string> {
  const next = new Set(selected);
  for (const c of items) {
    if (on) next.add(c.id);
    else next.delete(c.id);
  }
  return next;
}

/** How many of `items` are ticked: all, some or none. */
export function tickState(selected: ReadonlySet<string>, items: ObjectChange[]): "all" | "some" | "none" {
  const n = items.filter((c) => selected.has(c.id)).length;
  return n === 0 ? "none" : n === items.length ? "all" : "some";
}

/** How many statements of a script drop something (a default or a NOT NULL does not: they lose no data). */
export function countDrops(statements: string[]): number {
  return statements.filter((s) => /\bDROP\b(?!\s+(?:DEFAULT|NOT\s+NULL|IDENTITY|EXPRESSION)\b)/i.test(s)).length;
}

/** Whether a ticked difference exists only on the target: running the script drops it. */
export function dropsObjects(changes: ObjectChange[], selected: ReadonlySet<string>): boolean {
  return changes.some((c) => c.change === "gone" && selected.has(c.id));
}

/** Whether applying must be confirmed by typing the target schema: the script drops
 *  something, or the target is a production connection. */
export function needsTypedConfirm(statements: string[], production: boolean): boolean {
  return production || countDrops(statements) > 0;
}

/** Whether `typed` is the target schema, exactly. */
export const schemaConfirmed = (typed: string, schema: string) => schema !== "" && typed === schema;

/** The counts of each change among `changes`, for the badges of the header. */
export function changeCounts(changes: ObjectChange[]): { new: number; changed: number; gone: number } {
  return {
    new: changes.filter((c) => c.change === "new").length,
    changed: changes.filter((c) => c.change === "changed").length,
    gone: changes.filter((c) => c.change === "gone").length,
  };
}

/** A row of the side-by-side view: the left (source) and right (target) line, or null for a gap. */
export interface DiffRow {
  left: string | null;
  right: string | null;
  /** `same`; `del` only on the left; `add` only on the right; `mod` a line replaced by another. */
  kind: "same" | "del" | "add" | "mod";
}

/** Past this many line pairs the diff is not computed (it would freeze the dialog): the two sides are shown as they are. */
const MAX_CELLS = 4_000_000;

const lines = (text: string | null): string[] => (text === null || text === "" ? [] : text.replace(/\r\n?/g, "\n").replace(/\n$/, "").split("\n"));

/** The two definitions line by line, aligned: a longest-common-subsequence diff in which a
 *  run of removed lines facing a run of added ones becomes replaced lines side by side.
 *  Trailing spaces do not count as a difference. */
export function lineDiff(source: string | null, target: string | null): DiffRow[] {
  const a = lines(source);
  const b = lines(target);
  const same = (x: string, y: string) => x.trimEnd() === y.trimEnd();
  if (a.length * b.length > MAX_CELLS) return pairRuns(a, b);
  // common[i * width + j]: the common length of a[i..] and b[j..].
  const width = b.length + 1;
  const common = new Uint32Array((a.length + 1) * width);
  const at = (i: number, j: number) => common[i * width + j] ?? 0;
  const line = (list: string[], k: number) => list[k] ?? "";
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      common[i * width + j] = same(line(a, i), line(b, j)) ? at(i + 1, j + 1) + 1 : Math.max(at(i + 1, j), at(i, j + 1));
    }
  }
  const rows: DiffRow[] = [];
  let removed: string[] = [];
  let added: string[] = [];
  const flush = () => {
    rows.push(...pairRuns(removed, added));
    removed = [];
    added = [];
  };
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && same(line(a, i), line(b, j))) {
      flush();
      rows.push({ left: line(a, i), right: line(b, j), kind: "same" });
      i++;
      j++;
    } else if (j < b.length && (i === a.length || at(i, j + 1) >= at(i + 1, j))) {
      added.push(line(b, j++));
    } else {
      removed.push(line(a, i++));
    }
  }
  flush();
  return rows;
}

/** A run of removed lines next to a run of added ones: the first ones side by side, the rest alone. */
function pairRuns(removed: string[], added: string[]): DiffRow[] {
  const rows: DiffRow[] = [];
  for (let k = 0; k < Math.max(removed.length, added.length); k++) {
    const left = removed[k] ?? null;
    const right = added[k] ?? null;
    rows.push({ left, right, kind: left !== null && right !== null ? "mod" : left !== null ? "del" : "add" });
  }
  return rows;
}

/** Whether the diff has any line that differs. */
export const hasDifferences = (rows: DiffRow[]) => rows.some((r) => r.kind !== "same");
