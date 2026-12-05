import { INDICATOR_LABEL, type IndicatorCheck, type Spec } from "../types";
import type { Plan } from "./types";

export function numberText(n: number | null | undefined, digits = 3) {
  if (n == null || !Number.isFinite(n)) return "—";
  return n.toLocaleString("zh-CN", { maximumFractionDigits: digits });
}
export function unitCost(plan: Plan) {
  return plan.result.cost?.net_per_ton ?? plan.result.cost?.cif_per_ton;
}
export function nameOf(plan: Pick<Plan, "mode" | "kind">) {
  return `${plan.mode === "estimate" ? "估价" : "实价"} · ${plan.kind === "eval" ? "按铲验算" : "最低成本"}`;
}
function bounds(spec?: Spec) {
  if (!spec || spec.enabled === false) return "未启用";
  if (spec.direction === "Range") return `${spec.min ?? "—"} ～ ${spec.max ?? "—"}`;
  return spec.direction === "Upper" ? `≤ ${spec.max ?? "—"}` : `≥ ${spec.min ?? "—"}`;
}
function verdict(check: IndicatorCheck, spec?: Spec) {
  if (!spec || spec.enabled === false) return "—";
  if (check.method === "Unavailable" || check.evaluated_value === null) {
    return check.indicator === "petro" ? "待实测" : "无法判定";
  }
  if (check.status === "Fail") return "未达标";
  if (check.status === "TolerancePass") return "规则内";
  if (check.status === "Unverified") {
    if (spec.enforcement === "Priced") {
      const penalty = check.penalty_per_ton;
      return penalty != null && penalty > 0 ? `按条款计价（估算扣款 ${numberText(penalty, 2)} 元/吨）` : "按条款计价（估算）";
    }
    return "界内（估算）";
  }
  return "达标";
}
export function PlanView({ plan }: { plan: Plan }) {
  const { result } = plan;
  return <section className="dt-result">
    {!result.ok ? <p role="alert" className="dt-warn">{result.reason || "无法生成配方。"}</p> : <>
      <dl className="dt-summary">
        <div><dt>每吨成本</dt><dd>{numberText(unitCost(plan), 2)} <small>元/吨</small></dd></div>
        <div><dt>本单总成本</dt><dd>{numberText(result.cost?.total_net ?? result.cost?.total_cif, 2)} <small>元</small></dd></div>
        <div><dt>采购量</dt><dd>{numberText(plan.contract.tons)} <small>吨</small></dd></div>
      </dl>
      <h3>配煤清单</h3>
      <div className="dt-grid-frame"><table className="dt-grid"><thead><tr>
        <th>煤名</th><th className="dt-num">比例 %</th><th className="dt-num">吨数</th><th className="dt-num">铲数</th>
      </tr></thead><tbody>{result.orders.map(o => <tr key={o.coal}><td>{o.coal}</td>
        <td className="dt-num">{numberText(o.ratio * 100, 4)}</td><td className="dt-num">{numberText(o.tons, 2)}</td>
        <td className="dt-num">{numberText(o.shovels)}</td></tr>)}</tbody></table></div>
      <h3>合同验算</h3>
      <div className="dt-grid-frame"><table className="dt-grid"><thead><tr>
        <th>指标</th><th>合同界限</th><th className="dt-num">原值</th><th className="dt-num">判定值</th><th>结论</th>
      </tr></thead><tbody>{result.indicator_check.map(c => {
        const spec = plan.contract.specs.find(s => s.indicator === c.indicator);
        return <tr key={c.indicator}><td>{c.indicator === "CSR" ? "捣固 CSR" : INDICATOR_LABEL[c.indicator] ?? c.indicator}</td>
          <td>{bounds(spec)}</td><td className="dt-num">{c.method === "Unavailable" || c.evaluated_value === null ? "—" : numberText(c.evaluated_value ?? c.value, 6)}</td>
          <td className="dt-num">{numberText(c.judged_value, 6)}</td>
          <td className={c.status === "Fail" ? "dt-fail" : ""}>{verdict(c, spec)}</td></tr>;
      })}</tbody></table></div>
    </>}
    {result.warnings?.length > 0 && <ul className="dt-warnings">{result.warnings.map((w,i) => <li key={i}>{w}</li>)}</ul>}
  </section>;
}
