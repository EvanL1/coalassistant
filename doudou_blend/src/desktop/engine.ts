import type { AssaySummary } from "../AssayTable";
import { estimateRequest, pricedRequest } from "../domain/blendRequest";
import { isContractIncomplete } from "../domain/contract";
import { DEFAULT_SHOVEL_TONS } from "../storage";
import { INDICATOR_ORDER, type BlendResult, type Coal } from "../types";
import { invoke } from "./api";
import type { CoalRow, Contract, Plan, Snapshot } from "./types";

function wireCoal(row: CoalRow, mode: Plan["mode"], assay?: AssaySummary): Coal {
  const props: Coal["props"] = {};
  // petro 保留单煤计价规格，混配岩相只读取下方的同批实测值。
  for (const k of INDICATOR_ORDER) if (row[k] !== null) props[k] = row[k];
  for (const k of ["rran", "petro_sd", "rmax"] as const) {
    const value = assay?.[k];
    if (value != null) props[k] = value;
  }
  const { name, coal_type, form, province, city, county } = row;
  return {
    name, coal_type, form, province, city, county, props,
    fob: mode === "quote" ? row.fob ?? 0 : 0,
    frt: mode === "quote" ? row.frt ?? 0 : 0,
  };
}

export function preparePlan(data: Snapshot, contract: Contract, names: string[], ratios: Record<string, number> | null, mode: Plan["mode"]) {
  if (!(contract.tons > 0 && Number.isFinite(contract.tons)) || isContractIncomplete(contract.specs)) {
    throw new Error("请填完整合同的采购吨数和指标上下限。");
  }
  const pool = new Map(data.coals.filter(c => c.enabled && !c.archived).map(c => [c.name, c]));
  const batches = new Map(data.assays.map(a => [a.analysis_id, a]));
  let coals = [...new Set(names)].map(name => {
    const row = pool.get(name);
    if (!row) throw new Error(`「${name}」已停用或已更名，请刷新煤库。`);
    const assay = batches.get(row.assay_analysis_id ?? "");
    return { ...row, assay };
  });
  if (ratios) {
    const shares = ratios;
    const keys = Object.keys(shares);
    if (!keys.length || keys.some(k => !Number.isFinite(shares[k]) || shares[k] < 0)) {
      throw new Error("配比须填有限的非负份数。");
    }
    const positive = keys.filter(k => shares[k] > 0);
    if (!positive.length) throw new Error("至少一种煤的份数要大于零。");
    if (positive.some(k => !coals.some(c => c.name === k))) throw new Error("配比含有本单未选用的煤。");
    coals = coals.filter(c => positive.includes(c.name));
    ratios = Object.fromEntries(positive.map(k => [k, shares[k]]));
    if (mode === "quote" && coals.some(c => c.fob == null || c.fob <= 0)) {
      throw new Error("按实价验算时，每一种参配煤都需要填写出厂价。");
    }
  }
  if (mode === "quote") coals = coals.filter(c => c.fob != null && c.fob > 0);
  if (!ratios && coals.length < 2) {
    throw new Error(mode === "quote" ? "至少选择两种已填出厂价的煤。" : "请至少选择两种参配煤。");
  }
  const base = {
    specs: contract.specs, totalQuantity: contract.tons, priceFactor: data.price_factor,
    shovelTons: ratios ? null : contract.shovel_tons ?? DEFAULT_SHOVEL_TONS,
  };
  const input = coals.map(c => wireCoal(c, mode, c.assay));
  const request = mode === "estimate" ? estimateRequest(base, input) : pricedRequest(base, input);
  if (ratios) request.fixed_ratios = ratios;
  return { coals, request };
}

export async function runPlan(data: Snapshot, contract: Contract, names: string[], ratios: Record<string, number> | null, mode: Plan["mode"]): Promise<Plan> {
  const { coals, request } = preparePlan(data, contract, names, ratios, mode);
  const result: BlendResult = JSON.parse(await invoke<string>("solve", { input: JSON.stringify(request) }));
  const dates = (data.price_factor.benchmarks ?? []).map(b => b.date).filter(Boolean).sort();
  return { result, coals, contract, ratios, mode, kind: ratios ? "eval" : "solve", benchmark_date: dates.pop() };
}
