import { useState } from "react";
import { invoke } from "./api";
import { runPlan } from "./engine";
import type { Contract, Plan, Snapshot } from "./types";
import { ContractEditor } from "./ContractEditor";
import { nameOf, numberText, PlanView, unitCost } from "./PlanView";

interface Props {
  data: Snapshot;
  busy: boolean;
  action: (work: () => Promise<void>, message?: string) => Promise<boolean>;
  refresh: () => Promise<void>;
  latest: () => Promise<Snapshot>;
  dirty: (yes: boolean) => void;
  onEdit: () => void;
}
interface Calculation { key: string; stamp: string; plan: Plan }

export function Planner({ data, busy, action, refresh, latest, dirty, onEdit }: Props) {
  const [showContract, setContract] = useState(false);
  const [drafting, setDrafting] = useState(false);
  const [excluded, setExcluded] = useState<Set<number | null>>(new Set());
  const [fixed, setFixed] = useState<Record<string, { text: string; id: number | null }>>({});
  const [search, setSearch] = useState("");
  const [mode, setMode] = useState<Plan["mode"]>("estimate");
  const [runs, setRuns] = useState<Calculation[]>([]);
  const [active, setActive] = useState("");
  const candidates = data.coals.filter(c => c.enabled && !c.archived);
  const chosen = candidates.filter(c => !excluded.has(c.id));
  const visibleRuns = runs.filter(r => r.plan.mode === mode);
  const top = visibleRuns.find(r => r.key === active) ?? visibleRuns[visibleRuns.length - 1];
  const base = visibleRuns.find(r => r !== top);
  const busyInput = busy || drafting;
  const updateDraft = (b: boolean) => { dirty(b); setDrafting(b); };
  const quantities = (names: string[]) => Object.fromEntries(names.filter(name => Number(fixed[name]?.text) > 0)
    .map(name => [name, Number(fixed[name]?.text)]));
  function inputs(source: Snapshot, kind: Plan["kind"], priceMode: Plan["mode"]) {
    // 实价求解只比较本单已报价的煤。
    const enabled = source.coals.filter(c => c.enabled && !c.archived && !excluded.has(c.id));
    const rows = kind === "eval" ? enabled.filter(c => Number(fixed[c.name]?.text) > 0)
      : enabled.filter(c => priceMode !== "quote" || c.fob != null);
    const names = rows.map(c => c.name);
    const ratios = kind === "eval" ? quantities(names) : null;
    const batches = new Map(source.assays.map(a => [a.analysis_id, a]));
    const stamp = JSON.stringify([source.contract, rows.map(c => batches.get(c.assay_analysis_id ?? "")), rows.map(c => priceMode === "estimate"
      ? { ...c, fob: null, frt: null } : c), ratios, priceMode === "estimate" ? source.price_factor : null]);
    return { names, ratios, stamp };
  }
  async function calculate(kind: Plan["kind"]) {
    await action(async () => {
      const source = await latest();
      if (kind === "eval") {
        for (const [name, share] of Object.entries(fixed)) {
          if (!share.text.trim() || excluded.has(share.id)) continue;
          const n = Number(share.text);
          if (!Number.isFinite(n) || n < 0) throw Error(`「${name}」的铲数须为非负数。`);
          const row = source.coals.find(c => c.id === share.id);
          if (n > 0 && (!row || row.name !== name || row.archived || !row.enabled)) {
            throw Error(`「${name}」已更名、停用或删除。请清除铲数并按当前煤库重新填写。`);
          }
        }
      }
      const { names, ratios, stamp } = inputs(source, kind, mode);
      if (!names.length) throw Error(kind === "eval" ? "请勾选参与本单的煤，并输入正数铲数。" : "请在煤库启用候选煤，并勾选参与本单的煤。");
      if (mode === "quote" && kind === "eval" && names.some(name => source.coals.find(c => c.name === name)?.fob == null)) {
        throw Error("按实价验算时，每种配比煤都需要填写出厂价。");
      }
      const plan = await runPlan(source, source.contract, names, ratios, mode);
      const key = kind + "-" + mode;
      setRuns(prev => [...prev.filter(r => r.key !== key), { key, stamp, plan }]);
      setActive(key);
    });
  }
  const changed = (r: Calculation) => inputs(data, r.plan.kind, r.plan.mode).stamp !== r.stamp;
  const stale = !!top && changed(top);
  const costA = top && unitCost(top.plan), costB = base && unitCost(base.plan);
  const staleBase = !!base && changed(base);
  const compare = top && base && !stale && !staleBase
    && costA != null && costB != null ? costA - costB : null;
  return <>
    <div className="dt-toolbar dt-wrap">
      <strong>{data.contract.name}</strong><span>{numberText(data.contract.tons)} 吨</span>
      <button disabled={busyInput} aria-expanded={showContract} onClick={() => setContract(!showContract)}>{showContract ? "收起合同" : "编辑合同"}</button>
      <div className="dt-spacer"/><label>价格口径 <select disabled={busyInput} value={mode} onChange={e => setMode(e.target.value as Plan["mode"])}>
        <option value="estimate">基准估价</option><option value="quote">实际报价</option></select></label>
      <button className="dt-primary" disabled={busyInput} onClick={() => void calculate("solve")}>求最低成本</button>
      <button disabled={busyInput} onClick={() => void calculate("eval")}>按铲数验算</button>
    </div>
    {mode === "estimate" && <div className="dt-footnote">内置基准报价更新至 {data.price_factor.benchmarks?.map(b => b.date ?? "").filter(Boolean).sort().pop() || "日期未记录"}</div>}
    {showContract && <ContractEditor initial={data.contract} busy={busy} dirty={updateDraft}
      save={(contract: Contract) => action(async () => { await invoke("save_contract", { contract, previous: data.contract }); await refresh(); }, "已保存合同")} />}
    <div className="dt-split">
      <section className="dt-candidates"><div className="dt-subhead"><h2>本单候选煤</h2><span>已选 {chosen.length} 种</span></div>
        <div className="dt-toolbar"><input className="dt-search" aria-label="搜索本单候选煤" placeholder="搜索煤名" value={search} onChange={e => setSearch(e.target.value)} />
          <button disabled={busyInput} onClick={() => setExcluded(new Set())}>全选</button>
          <button disabled={busyInput} onClick={() => setExcluded(new Set(candidates.map(c => c.id)))}>清空</button></div>
        <div className="dt-grid-frame dt-grow"><table className="dt-grid"><thead><tr>
          <th>参配</th><th>煤名</th><th className="dt-num">铲数 / 份数</th>{mode === "quote" && <th className="dt-num">到厂价（元/吨）</th>}
        </tr></thead><tbody>{candidates.filter(c => c.name.includes(search.trim())).map(c => <tr key={c.id}>
          <td><input type="checkbox" disabled={busyInput} aria-label={c.name + "参配"} checked={!excluded.has(c.id)}
            onChange={e => { const next = new Set(excluded); if (e.target.checked) next.delete(c.id); else next.add(c.id); setExcluded(next); }} /></td>
          <td>{c.name}</td><td className="dt-num"><input className="dt-quantity" type="number" min="0" step="any" aria-label={c.name + "铲数"}
            value={fixed[c.name]?.text ?? ""} disabled={busyInput || excluded.has(c.id)} onChange={e => setFixed({ ...fixed, [c.name]: { text: e.target.value, id: c.id } })} /></td>
          {mode === "quote" && <td className="dt-num">{c.fob == null ? "未报价" : numberText(c.fob + (c.frt ?? 0), 2)}</td>}
        </tr>)}</tbody></table>
          {!candidates.length && <p className="dt-empty">请在煤炭数据库启用候选煤。</p>}</div>
        <div className="dt-footnote"><button disabled={busyInput} onClick={onEdit}>编辑煤质与报价</button>
          <button disabled={busyInput || !Object.values(fixed).some(v => v.text !== "")} onClick={() => setFixed({})}>清除铲数</button></div>
      </section>
      <section className="dt-output"><div className="dt-subhead"><h2>计算结果</h2>
        {visibleRuns.length > 1 && <select aria-label="查看方案" disabled={busy} value={top?.key} onChange={e => setActive(e.target.value)}>
          {visibleRuns.map(r => <option key={r.key} value={r.key}>{nameOf(r.plan)}</option>)}</select>}
        {visibleRuns.length === 1 && top && <span>{nameOf(top.plan)}</span>}</div>
        {top ? <>
          {stale && <p className="dt-warn">本方案的输入已变化，请重新计算。</p>}
          {!stale && staleBase && base && <p className="dt-warn">{nameOf(base.plan)}的输入已变化，请重新计算后对比。</p>}
          {compare != null && base && <div className="dt-comparison">比{nameOf(base.plan)}每吨{compare >= 0 ? "高" : "低"} {numberText(Math.abs(compare), 2)} 元，整单相差 {numberText(Math.abs(compare * data.contract.tons), 2)} 元</div>}
          <div className="dt-result-scroll">
            {compare != null && base && <details className="dt-compare-details"><summary>逐项对比</summary>
              <table className="dt-grid"><thead><tr><th>判定值</th><th>{nameOf(top.plan)}</th><th>{nameOf(base.plan)}</th></tr></thead>
                <tbody>{top.plan.result.indicator_check.map(c => <tr key={c.indicator}><td>{c.label_zh}</td>
                  <td>{numberText(c.judged_value)}</td><td>{numberText(base.plan.result.indicator_check.find(b => b.indicator === c.indicator)?.judged_value)}</td></tr>)}</tbody></table>
            </details>}
            <PlanView plan={top.plan}/></div>
        </> : <p className="dt-empty">选择候选煤后求最低成本；已有配方可填入铲数验算。</p>}
      </section>
    </div>
  </>;
}
