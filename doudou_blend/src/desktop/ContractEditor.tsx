import { useState } from "react";
import { INDICATOR_LABEL, type Spec } from "../types";
import type { Contract } from "./types";

interface Props {
  initial: Contract;
  busy: boolean;
  save: (contract: Contract) => Promise<boolean>;
  dirty: (yes: boolean) => void;
}

export function ContractEditor({ initial, busy, save, dirty }: Props) {
  const [draft, setDraft] = useState<Contract | null>(null);
  const [error, setError] = useState("");
  const form = draft ?? initial;
  const update = (c: Contract) => { setDraft(c); dirty(true); setError(""); };
  const cancel = () => { setDraft(null); dirty(false); setError(""); };
  const setSpec = (key: string, change: Partial<Spec>) =>
    update({ ...form, specs: form.specs.map(s => s.indicator === key ? { ...s, ...change } : s) });
  const submit = async () => {
    if (!form.name.trim() || !Number.isFinite(form.tons) || form.tons <= 0) { setError("请填写合同名称和正数吨位。"); return; }
    if (form.shovel_tons != null && (!Number.isFinite(form.shovel_tons) || form.shovel_tons <= 0)) { setError("每铲吨数应大于零。"); return; }
    for (const s of form.specs.filter(s => s.enabled !== false)) {
      const needMin = s.direction !== "Upper", needMax = s.direction !== "Lower";
      if ((needMin && (s.min == null || s.min < 0)) || (needMax && (s.max == null || s.max < 0))
          || (needMin && needMax && s.min! > s.max!)) { setError(`请检查${INDICATOR_LABEL[s.indicator]}的合同界限。`); return; }
    }
    if (await save({ ...form, name: form.name.trim() })) cancel();
  };
  return <fieldset className="dt-contract" disabled={busy}><legend>当前合同</legend>
    <div className="dt-formline">
      <label>合同名 <input value={form.name} onChange={e => update({ ...form, name: e.target.value })} /></label>
      <label>采购吨数 <input type="number" min="0" step="any" value={form.tons || ""} onChange={e => update({ ...form, tons: Number(e.target.value) })} /></label>
      <label>每铲吨数 <input type="number" min="0" step="any" value={form.shovel_tons ?? ""} placeholder="3"
        onChange={e => update({ ...form, shovel_tons: e.target.value === "" ? undefined : Number(e.target.value) })} /></label>
    </div>
    <div className="dt-contract-grid"><table className="dt-grid"><thead><tr><th>指标</th><th>启用</th><th>方向</th><th>下限</th><th>上限</th><th>判定规则</th></tr></thead>
      <tbody>{form.specs.map(s => {
        const label = s.indicator === "CSR" ? "捣固 CSR" : INDICATOR_LABEL[s.indicator] ?? s.indicator;
        const acceptance = s.acceptance ?? { mode: s.indicator === "petro" ? "Raw" : "Truncate", decimals: 1, tolerance: 0 };
        return <tr key={s.indicator}><td>{label}</td><td><input type="checkbox" aria-label={label + "启用"} checked={s.enabled !== false}
          onChange={e => setSpec(s.indicator, { enabled: e.target.checked })}/></td>
          <td><select value={s.direction} aria-label={label + "方向"} onChange={e => setSpec(s.indicator, { direction: e.target.value as Spec["direction"] })}>
            <option value="Lower">下限</option><option value="Upper">上限</option><option value="Range">范围</option></select></td>
          {(["min","max"] as const).map(k => <td key={k}><input type="number" step="any" value={s[k] ?? ""} aria-label={label + (k === "min" ? "下限" : "上限")}
            disabled={s.enabled === false || s.direction === (k === "min" ? "Upper" : "Lower")}
            onChange={e => setSpec(s.indicator, { [k]: e.target.value ? Number(e.target.value) : null })} /></td>)}
          <td>{acceptance.mode === "Raw" ? "原值" : `${acceptance.mode === "Round" ? "四舍五入" : "截断"}至${acceptance.decimals ?? 0}位小数`}</td></tr>;
      })}</tbody></table></div>
    {error && <p role="alert" className="dt-warn">{error}</p>}
    <div className="dt-actions"><button className="dt-primary" disabled={!draft} onClick={() => void submit()}>保存合同</button>
      <button disabled={!draft} onClick={cancel}>取消修改</button></div>
  </fieldset>;
}
