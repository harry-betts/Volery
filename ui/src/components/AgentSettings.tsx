// An agent's settings (model, effort and the rest) as plain pickers, for forms
// that start an agent: only what's changed from the agent's default is sent.

import type { AgentInfo } from "../generated/AgentInfo";
import type { AgentOption } from "../generated/AgentOption";
import { labelChoices, optionName, rank } from "../lib/agentOptions";
import { Field, inputClass } from "./ui";

/** The settings an agent offers, model first (modes left out: they're picked elsewhere or not at all). */
export function agentSettings(agent: AgentInfo | undefined): AgentOption[] {
  if (!agent) return [];
  if (agent.options.length) return agent.options.filter((o) => o.category !== "mode").sort((a, b) => rank(a) - rank(b));
  return agent.models.length && agent.model_option ? [{ id: agent.model_option, name: "Model", category: "model", choices: agent.models, default: agent.default_model }] : [];
}

/** Picks that differ from the defaults and are still offered, as a start config. */
export function changedSettings(options: AgentOption[], picked: Record<string, string>): [string, string][] {
  return options.flatMap((o): [string, string][] => {
    const v = picked[o.id];
    return v && v !== o.default && o.choices.some((c) => c.id === v) ? [[o.id, v]] : [];
  });
}

/** "Model: Opus 5.5" and so on, for a closed options summary. */
export function settingsSummary(agent: AgentInfo | undefined, options: AgentOption[], picked: Record<string, string>) {
  return changedSettings(options, picked).map(([id, v]) => {
    const o = options.find((x) => x.id === id)!;
    return `${optionName(o.id, o.name, agent?.id)}: ${labelChoices(o.choices, o.default, v).find((c) => c.id === v)?.label ?? v}`;
  });
}

export function AgentSettingsFields({
  agent,
  options,
  picked,
  onPick,
  labelSuffix = "",
}: {
  agent: AgentInfo;
  options: AgentOption[];
  picked: Record<string, string>;
  onPick: (id: string, value: string) => void;
  labelSuffix?: string;
}) {
  return (
    <>
      {options.map((o) => {
        const v = picked[o.id] && o.choices.some((c) => c.id === picked[o.id]) ? picked[o.id] : (o.default ?? "");
        return (
          <Field key={o.id} label={optionName(o.id, o.name, agent.id) + labelSuffix}>
            <select className={inputClass} value={v} onChange={(e) => onPick(o.id, e.target.value)}>
              {!o.default && <option value="">Agent decides</option>}
              {labelChoices(o.choices, o.default, v || o.default).map((c) => (
                <option key={c.id} value={c.id} title={c.description ?? undefined}>
                  {c.label}
                </option>
              ))}
            </select>
          </Field>
        );
      })}
    </>
  );
}
