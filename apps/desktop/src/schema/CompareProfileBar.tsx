import { useEffect, useState } from "react";
import { api, type CompareProfile, type SavedConnection, toCommandError } from "../api";
import { t } from "../i18n";
import { toast } from "../ui/toast";
import { nameProblem, pickerOrder, resolve } from "./compareProfilesModel";

/** The saved comparison profiles, loaded once, and what changes them. */
export function useCompareProfiles() {
  const [all, setAll] = useState<CompareProfile[]>([]);
  useEffect(() => {
    let current = true;
    api
      .listCompareProfiles()
      .then((list) => current && setAll(list))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);
  return {
    all,
    /** Saves `profile`; the list follows. Throws the error of the save. */
    async save(profile: CompareProfile): Promise<CompareProfile> {
      const kept = await api.saveCompareProfile(profile);
      setAll((list) => (list.some((p) => p.id === kept.id) ? list.map((p) => (p.id === kept.id ? kept : p)) : [...list, kept]));
      return kept;
    },
    async remove(id: string) {
      setAll(await api.deleteCompareProfile(id));
    },
  };
}

interface PickerProps {
  /** The profiles of this dialog's kind that start from what it compares. */
  profiles: CompareProfile[];
  connections: SavedConnection[];
  disabled: boolean;
  /** The profile in use, which the picker shows. */
  active: CompareProfile | null;
  /** A profile was picked: `run` is true for the Run button, which compares at once. */
  onPick: (profile: CompareProfile | null, run: boolean) => void;
  onError: (message: string) => void;
  onDelete: (id: string) => Promise<void>;
}

/** Picks a saved comparison: it fills the dialog, and Run compares with one click. A profile
 *  whose connection was deleted is listed but cannot be picked. */
export function CompareProfilePicker({ profiles, connections, disabled, active, onPick, onError, onDelete }: PickerProps) {
  if (profiles.length === 0) return null;
  const ordered = pickerOrder(profiles, connections);
  const usable = active !== null && !("missing" in resolve(active, connections));
  return (
    <div className="row compare-profile-picker" data-field="compare-profile">
      <label className="field grow">
        <span>{t("Saved comparison")}</span>
        <select
          value={active?.id ?? ""}
          disabled={disabled}
          data-field="profile-select"
          onChange={(e) => onPick(profiles.find((p) => p.id === e.target.value) ?? null, false)}
        >
          <option value="">{t("(none)")}</option>
          {ordered.map((p) => (
            <option key={p.id} value={p.id} disabled={"missing" in resolve(p, connections)}>
              {"missing" in resolve(p, connections) ? t("{name} (connection deleted)", { name: p.name }) : p.name}
            </option>
          ))}
        </select>
      </label>
      <button type="button" className="primary" data-field="profile-run" disabled={disabled || !usable} onClick={() => active && onPick(active, true)}>
        {t("Run")}
      </button>
      <button
        type="button"
        data-field="profile-delete"
        disabled={disabled || active === null}
        onClick={() => {
          if (!active) return;
          onDelete(active.id)
            .then(() => onPick(null, false))
            .catch((e) => onError(toCommandError(e).message));
        }}
      >
        {t("Delete profile")}
      </button>
    </div>
  );
}

interface SaveProps {
  /** The profile in use: saving keeps its id, so that it is changed, not copied. */
  active: CompareProfile | null;
  all: CompareProfile[];
  /** The profile to save under `name`, from what the dialog has now. */
  build: (name: string, id: string) => CompareProfile;
  save: (profile: CompareProfile) => Promise<CompareProfile>;
  /** The profile as kept. */
  onSaved: (profile: CompareProfile) => void;
  disabled?: boolean;
}

/** "Save profile…": asks for a name, and saves the comparison as it is now. */
export function SaveCompareProfile({ active, all, build, save, onSaved, disabled }: SaveProps) {
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const problem = nameProblem(name, all, active?.id ?? null);

  async function submit() {
    if (problem) return;
    setError(null);
    try {
      const kept = await save(build(name, crypto.randomUUID()));
      toast(t("Profile {name} saved", { name: kept.name }), "ok");
      onSaved(kept);
      setNaming(false);
    } catch (e) {
      setError(toCommandError(e).message);
    }
  }

  if (!naming) {
    return (
      <button
        type="button"
        data-field="save-profile"
        disabled={disabled}
        onClick={() => {
          setName(active?.name ?? "");
          setError(null);
          setNaming(true);
        }}
      >
        {t("Save profile…")}
      </button>
    );
  }
  return (
    <span className="row compare-profile-save">
      <input
        autoFocus
        data-field="profile-name"
        aria-label={t("Name")}
        placeholder={t("Name")}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") void submit();
          if (e.key === "Escape") {
            e.stopPropagation();
            setNaming(false);
          }
        }}
      />
      <button type="button" className="primary" data-field="profile-save" disabled={problem !== null} title={problem === "taken" ? t("A profile has this name already.") : undefined} onClick={() => void submit()}>
        {t("Save")}
      </button>
      <button type="button" onClick={() => setNaming(false)}>
        {t("Cancel")}
      </button>
      {error && <span className="notice error small" data-field="profile-error">{error}</span>}
    </span>
  );
}
