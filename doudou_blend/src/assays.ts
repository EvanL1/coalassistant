import { apiJson } from "./http";
import { applyBatchAssay, type ResolvedCoal } from "./domain/resolvedCoal";
import type { CoalPrefs } from "./storage";
import type { AssaySummary } from "./AssayTable";

export const loadAssays = () => apiJson<AssaySummary[]>("/api/coal-assays", { cache: "no-store" });


/** 求解和询价存档只采用本次按分析编号核实过的测值。 */
export async function freshAssayCoals(coals: ResolvedCoal[], prefs: CoalPrefs): Promise<ResolvedCoal[]> {
  const ids = coals.map(coal => prefs[coal.name]?.reflectance_assay?.analysis_id);
  const reports = new Map<string, AssaySummary>();
  if (ids.some(Boolean)) {
    try {
      for (const report of await loadAssays()) reports.set(report.analysis_id, report);
    } catch {
      reports.clear();
    }
  }
  return coals.map((coal, i) => {
    const props = { ...coal.props };
    applyBatchAssay(props, reports.get(ids[i] ?? ""));
    return { ...coal, props };
  });
}
