import type { AssaySummary } from "../AssayTable";
import type { BlendResult, IndicatorKey, PriceFactor, Spec } from "../types";

export type CoalRow = Record<IndicatorKey, number | null> & {
  id: number | null;
  assay_analysis_id: string | null;
  name: string;
  enabled: boolean;
  archived: boolean;
  coal_type: string | null;
  province: string | null;
  city: string | null;
  county: string | null;
  form: string | null;
  fob: number | null;
  frt: number | null;
};
export interface Contract {
  name: string;
  tons: number;
  shovel_tons?: number;
  specs: Spec[];
}
export interface Plan {
  contract: Contract;
  mode: "estimate" | "quote";
  kind: "solve" | "eval";
  coals: (CoalRow & { assay?: AssaySummary })[];
  ratios: Record<string, number> | null;
  result: BlendResult;
  benchmark_date?: string;
}
export interface HistoryRow {
  id: number;
  created_at: string;
  plan: Plan;
  measured_csr: number | null;
}
export interface Snapshot {
  path: string;
  assays: AssaySummary[];
  coals: CoalRow[];
  contract: Contract;
  history: HistoryRow[];
  price_factor: PriceFactor;
}
