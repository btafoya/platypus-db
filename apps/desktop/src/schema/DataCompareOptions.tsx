import { t } from "../i18n";
import { needsMapping, targetOf, toggled, type TableChoices } from "./dataSyncModel";

interface Props {
  choices: TableChoices;
  /** The columns of the source table and of the target table. */
  source: string[];
  target: string[];
  disabled: boolean;
  onChange: (choices: TableChoices) => void;
}

/** The choices that shape a table comparison: the columns rows are matched by, the columns
 *  left out, and, when the target names columns differently, which goes to which. */
export function DataCompareOptions({ choices, source, target, disabled, onChange }: Props) {
  const set = (patch: Partial<TableChoices>) => onChange({ ...choices, ...patch });
  return (
    <div className="data-compare-options">
      <fieldset className="field" data-field="key">
        <legend>{t("Match rows by")}</legend>
        <div className="muted small">
          {choices.key.length === 0 ? t("The primary key, or a unique key of the table") : t("The columns ticked, which should tell the rows apart")}
        </div>
        <div className="row wrap">
          {source.map((c) => (
            <label key={c} className="check">
              <input
                type="checkbox"
                data-field={`key-${c}`}
                checked={choices.key.includes(c)}
                disabled={disabled}
                onChange={(e) => set({ key: toggled(choices.key, c, e.target.checked), exclude: e.target.checked ? choices.exclude.filter((x) => x !== c) : choices.exclude })}
              />
              <span>{c}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <fieldset className="field" data-field="exclude">
        <legend>{t("Leave out of the comparison")}</legend>
        <div className="row wrap">
          {source.map((c) => (
            <label key={c} className="check">
              <input
                type="checkbox"
                data-field={`exclude-${c}`}
                checked={choices.exclude.includes(c)}
                disabled={disabled || choices.key.includes(c)}
                onChange={(e) => set({ exclude: toggled(choices.exclude, c, e.target.checked) })}
              />
              <span>{c}</span>
            </label>
          ))}
        </div>
      </fieldset>
      {needsMapping(source, target) && (
        <fieldset className="field" data-field="mapping">
          <legend>{t("Columns of the target")}</legend>
          <div className="muted small">{t("The target names some columns differently: choose the column each goes to.")}</div>
          {source.map((c) => (
            <label key={c} className="row">
              <code className="grow">{c}</code>
              <span>→</span>
              <select
                data-field={`map-${c}`}
                value={targetOf(c, choices.mapping, target)}
                disabled={disabled || choices.exclude.includes(c)}
                onChange={(e) => set({ mapping: { ...choices.mapping, [c]: e.target.value } })}
              >
                <option value="">{t("(none)")}</option>
                {target.map((n) => (
                  <option key={n}>{n}</option>
                ))}
              </select>
            </label>
          ))}
        </fieldset>
      )}
    </div>
  );
}
