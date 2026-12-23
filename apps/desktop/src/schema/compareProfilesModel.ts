// The pure logic of the saved comparison profiles (CompareProfilePicker.tsx, the compare
// dialogs): building a profile from what a dialog has, which differences or tables it keeps
// unticked, which profiles a dialog offers, and whether a profile can run. Types only from the
// app: the unit tests load this module without it.
import type { CompareDataChoices, CompareKind, CompareProfile, CompareSide } from "../api";
import type { TableChoices } from "./dataSyncModel";

/** The connection of a side, as far as these helpers need it. */
interface Named {
  id: string;
}

/** A side of a comparison. A table is given for the comparison of two tables only. */
export function sideOf(connectionId: string, database: string | null, schema: string, table?: string): CompareSide {
  return table === undefined ? { connection_id: connectionId, database, schema } : { connection_id: connectionId, database, schema, table };
}

/** The choices of a table comparison as a profile keeps them (snake case, like the rest of the file). */
export function dataOf(choices: TableChoices): CompareDataChoices {
  return {
    filter: choices.filter,
    target_filter: choices.targetFilter,
    delete_missing: choices.deleteMissing,
    key: [...choices.key],
    mapping: { ...choices.mapping },
    exclude: [...choices.exclude],
  };
}

/** The choices a profile keeps, as the dialog holds them. */
export function choicesOf(data: CompareDataChoices): TableChoices {
  return {
    filter: data.filter,
    targetFilter: data.target_filter,
    deleteMissing: data.delete_missing,
    key: [...data.key],
    mapping: { ...data.mapping },
    exclude: [...data.exclude],
  };
}

/** The ids (or names) in `all` that are not in `ticked`: what the user left unticked, in the order of `all`. */
export function unticked(all: readonly string[], ticked: ReadonlySet<string>): string[] {
  return all.filter((id) => !ticked.has(id));
}

/** `ticked` without what the profile leaves out: a re-run keeps the same exclusions. What the
 *  profile never saw (new differences) is ticked as it would be without a profile. */
export function withoutExcluded(ticked: ReadonlySet<string>, excluded: readonly string[]): Set<string> {
  const skip = new Set(excluded);
  return new Set([...ticked].filter((id) => !skip.has(id)));
}

/** Whether `profile` starts from `side`: the same connection, database and schema, and table when it is one. */
export function startsFrom(profile: CompareProfile, side: CompareSide): boolean {
  const s = profile.source;
  return s.connection_id === side.connection_id && (s.database ?? null) === (side.database ?? null) && s.schema === side.schema && (s.table ?? null) === (side.table ?? null);
}

/** The profiles of `kind` that start from `side`, by name. */
export function profilesFor(all: readonly CompareProfile[], kind: CompareKind, side: CompareSide): CompareProfile[] {
  return all.filter((p) => p.kind === kind && startsFrom(p, side)).sort((a, b) => a.name.localeCompare(b.name));
}

/** The connections of a profile, or the id of the one that was deleted: such a profile
 *  cannot run, and the list says which connection it lacks. */
export function resolve<T extends Named>(profile: CompareProfile, connections: readonly T[]): { source: T; target: T } | { missing: string } {
  const source = connections.find((c) => c.id === profile.source.connection_id);
  if (!source) return { missing: profile.source.connection_id };
  const target = connections.find((c) => c.id === profile.target.connection_id);
  if (!target) return { missing: profile.target.connection_id };
  return { source, target };
}

/** What is wrong with a name typed for a profile, or `null`. A name another profile has (apart
 *  from case) is refused unless it is the profile being saved again. */
export function nameProblem(name: string, all: readonly CompareProfile[], own: string | null): "empty" | "taken" | null {
  const wanted = name.trim().toLowerCase();
  if (wanted === "") return "empty";
  return all.some((p) => p.id !== own && p.name.trim().toLowerCase() === wanted) ? "taken" : null;
}

/** `profile` with its name and the parts a save changes; the id is kept when saving again. */
export function saved(profile: CompareProfile | null, name: string, parts: Omit<CompareProfile, "id" | "name">, id: string): CompareProfile {
  return { ...parts, id: profile?.id ?? id, name: name.trim() };
}

/** Whether a profile can be run from a scheduled task: only a comparison of schemas. */
export const schedulable = (profile: CompareProfile): boolean => profile.kind === "schema";

/** The profiles of the list in the picker's order, with those that cannot run (a connection
 *  deleted) last. */
export function pickerOrder<T extends Named>(all: readonly CompareProfile[], connections: readonly T[]): CompareProfile[] {
  const broken = (p: CompareProfile) => ("missing" in resolve(p, connections) ? 1 : 0);
  return [...all].sort((a, b) => broken(a) - broken(b) || a.name.localeCompare(b.name));
}
