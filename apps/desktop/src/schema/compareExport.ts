import { save } from "@tauri-apps/plugin-dialog";
import { api, type ChangelogFormat, type SavedConnection, type TableScript } from "../api";

/** Where the script goes: the SQL editor of the target, or a migration file for a tool. */
export type Output = "editor" | ChangelogFormat;

/** `yyyyMMddHHmmss` in UTC: the version of a Flyway migration and the id of a Liquibase one. */
const timestamp = () => new Date().toISOString().replace(/\.\d+Z$/, "").replace(/[-:T]/g, "");

/** Asks where to save the migration file and writes it; `false` when the dialog is cancelled. */
export async function writeChangelog(
  driver: SavedConnection["driver"],
  script: TableScript,
  format: ChangelogFormat,
  sourceSchema: string,
  targetSchema: string,
): Promise<boolean> {
  const stamp = timestamp();
  // The description is English whatever the language: it names a file other tools read.
  const description = `make ${targetSchema} like ${sourceSchema}`;
  const defaultPath = format === "flyway" ? await api.flywayFileName(stamp, description) : `changelog-${stamp}.sql`;
  const path = await save({ defaultPath, filters: [{ name: "SQL", extensions: ["sql"] }] });
  if (typeof path !== "string") return false;
  await api.writeTextFile(path, await api.schemaChangelog(driver, script, format, description, "platypusdb", stamp));
  // SQLite's PRAGMA foreign_keys does nothing inside the transaction Flyway runs a migration
  // in: its script configuration file runs this one outside of it.
  if (format === "flyway" && script.before.length + script.after.length > 0) {
    await api.writeTextFile(`${path}.conf`, "executeInTransaction=false\n");
  }
  return true;
}
