import { fetchBenchmarks, solverPriceFactor, toRequestBenchmark } from "../benchmarks";
import type { Benchmark, BlendRequest, Coal, CoalMaster, IndicatorKey, MasterPriceFactor, PriceFactor, PurchaseTerms, Spec } from "../types";
import { withoutUnusedBound } from "./contract";
import { toEstimateCoal, type ResolvedCoal } from "./resolvedCoal";

/*
 * 今日页 (估价求解) 与询价精算共用的请求拼装. 两者合同、吨数、一铲、价格因子完全一样, 只差:
 * 煤放 coals 还是 extra_coals、带不带价、estimate_unpriced 开不开 —— 配方的差别只来自价格.
 */

/** 调用方在 await 前冻结本次输入. */
export interface BlendBase {
  specs: Spec[];
  totalQuantity: number;
  shovelTons: number | null;
  priceFactor: PriceFactor;
}

/** 当前合同: 用户改过就用用户的, 否则用 master 默认合同. */
export function currentContract(
  userContract: Spec[] | null,
  master: Pick<CoalMaster, "default_contract">,
): { specs: Spec[]; name: string } {
  return userContract
    ? { specs: userContract, name: "用户自定义合同" }
    : { specs: master.default_contract.specs, name: master.default_contract.name };
}

export interface LoadedPriceFactor {
  priceFactor: PriceFactor;
  /** 基准报价没取到 (服务异常、断网), 这次退回了内置基准: 估价可能不是最新的. */
  benchmarksStale: boolean;
}

/**
 * 估价按基准报价 (分煤种、带报价日; 旧报价服务端已按钢铁网指数推算到今天, 推算不了的按原值);
 * 取不到就用 master 自带的默认基准. 两样都没有就只剩 master 价格因子自带的 market_price (若配了),
 * 否则估不出价. 系数表来自 master (数据不是代码).
 */
export async function loadPriceFactorWithStatus(
  priceFactor: MasterPriceFactor,
): Promise<LoadedPriceFactor> {
  let fetched: Benchmark[] = [];
  let benchmarksStale = false;
  try {
    fetched = (await fetchBenchmarks({ strict: true })).map(toRequestBenchmark);
  } catch {
    benchmarksStale = true;
  }
  const benchmarks = fetched.length > 0 ? fetched : (priceFactor.benchmarks ?? []);
  return {
    priceFactor: {
      ...solverPriceFactor(priceFactor),
      ...(benchmarks.length > 0 ? { benchmarks } : {}),
    },
    benchmarksStale,
  };
}

function requestBase(base: BlendBase): BlendRequest {
  return {
    coals: [],
    specs: base.specs.map(withoutUnusedBound),
    total_quantity: base.totalQuantity,
    // 现场铲车配煤: 每种煤要么不用、要么至少一铲, 按整铲配.
    shovel_tons: base.shovelTons ?? undefined,
    truncate_decimal: true,
  };
}

/** 估价求解: 煤全在 extra_coals 里, estimate_unpriced 让核心按估算价把它们并入煤池. */
export function estimateRequest(base: BlendBase, coals: Coal[]): BlendRequest {
  return {
    ...requestBase(base),
    price_factor: { ...base.priceFactor, extra_coals: coals, estimate_unpriced: true },
  };
}

export interface QuotedCoal {
  coal: ResolvedCoal;
  fob: number;
  frt: number;
  props: Partial<Record<IndicatorKey, number>>;
  purchaseTerms?: PurchaseTerms | null;
}

/**
 * 询价精算: 只含出厂价与运费齐全的煤, 按当场报价进 LP; extra_coals 为空、不估价并入.
 * 价格因子照带, 核心据此给出每种煤的 报价 − 估价 (coal_values[].gap).
 */
export function quoteRequest(base: BlendBase, quoted: QuotedCoal[]): BlendRequest {
  const coals = quoted.flatMap((item) => {
    const coal = toEstimateCoal(item.coal, item.purchaseTerms);
    if (!coal || !Number.isFinite(item.fob) || item.fob <= 0 || !Number.isFinite(item.frt) || item.frt < 0) return [];
    return [{ ...coal, props: { ...coal.props, ...item.props }, fob: item.fob, frt: item.frt }];
  });
  return pricedRequest(base, coals);
}

/** 已取得本批出厂价时，网页询价与离线煤库使用同一计价口径。 */
export function pricedRequest(base: BlendBase, coals: Coal[]): BlendRequest {
  return {
    ...requestBase(base),
    coals,
    price_factor: { ...base.priceFactor, extra_coals: [], estimate_unpriced: false },
  };
}
