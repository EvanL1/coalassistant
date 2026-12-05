// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { preparePlan, runPlan } from "./engine";
import { invoke, read } from "./api";
import type { CoalRow, Contract, Snapshot } from "./types";
import type { BlendResult } from "../types";

const sample: CoalRow = {
  id: 1, assay_analysis_id: null, name: "甲", enabled: true, archived: false, coal_type: "焦煤", form: "精煤",
  city: null, county: null, province: null, S: 1.3, A: 10, V: 21, G: 80,
  Y: 16, petro: .01, CSR: null, M: 8, fob: 2000, frt: 60,
};
const contract: Contract = { name: "万吨合同", tons: 10000, specs: [{ indicator: "CSR", direction: "Lower", min: 67 }] };
const data: Snapshot = { assays: [], path: "配煤.sqlite3", coals: [sample, { ...sample, id: 2, name: "乙", fob: 1500, frt: null },
  { ...sample, id: 3, name: "丙", fob: null }, { ...sample, id: 4, name: "示例停用矿", archived: true }],
  contract, price_factor: { adjusts: [], benchmarks: [] }, history: [] };
const names = ["甲", "乙", "丙"];
const result = { ok: true, recipe: { 甲: 1 }, orders: [{ coal: "甲", ratio: 1, tons: 10000 }], warnings: [],
  cost: { fob_per_ton: 2000, frt_per_ton: 60, cif_per_ton: 2060, total_cif: 20600000 },
  indicator_check: [{ indicator: "CSR", label_zh: "强度", min: 67, value: 68.15, judged_value: 68.1,
    evaluated_value: 68.15, status: "Unverified", binding: false }] } satisfies BlendResult;

afterEach(() => { Reflect.deleteProperty(window, "__TAURI__"); });

describe("离线求解与本地文件", () => {
  it("共用网页估价和实价的请求，报价与估价互不串用", () => {
    const estimate = preparePlan(data, contract, names, null, "estimate").request;
    expect(estimate.coals).toEqual([]);
    expect(estimate.price_factor?.extra_coals?.map(c => c.fob)).toEqual([0, 0, 0]);
    expect(estimate.shovel_tons).toBe(3);
    const quote = preparePlan(data, { ...contract, shovel_tons: 7 }, names, null, "quote").request;
    expect(quote.coals.map(c => [c.name, c.fob, c.frt])).toEqual([["甲", 2000, 60], ["乙", 1500, 0]]);
    expect(quote.coals[0].props.CSR).toBeUndefined();
    expect(quote.shovel_tons).toBe(7);
  });
  it("按份数验算时保留原比例，未报价的参配煤必须补实价", () => {
    const fixed = preparePlan(data, contract, names, { 甲: 2, 乙: 3, 丙: 0 }, "quote").request;
    expect(fixed.shovel_tons).toBeUndefined();
    expect(fixed.fixed_ratios).toEqual({ 甲: 2, 乙: 3 });
    expect(() => preparePlan(data, contract, names, { 丙: 1 }, "quote")).toThrow("出厂价");
  });
  it("更名、停用、缺合同、缺候选或份数错误时给出具体原因", () => {
    for (const bad of ["示例停用矿", "不存在"]) expect(() => preparePlan(data, contract, [bad], null, "estimate")).toThrow("更名");
    expect(() => preparePlan(data, { ...contract, tons: 0 }, names, null, "estimate")).toThrow("采购吨数");
    expect(() => preparePlan(data, contract, ["甲"], null, "estimate")).toThrow("两种");
    expect(() => preparePlan(data, contract, ["甲", "丙"], null, "quote")).toThrow("出厂价");
    for (const bad of [{}, { 甲: 0 }, { 甲: -1 }, { 甲: Infinity }, { 外部煤: 3 }] as Record<string, number>[]) {
      expect(() => preparePlan(data, contract, names, bad, "estimate")).toThrow();
    }
  });
  it("通过桌面命令按输入配比验算", async () => {
    const native = vi.fn(async (cmd: string): Promise<unknown> => cmd === "read" ? data : cmd === "solve" ? JSON.stringify(result) : true);
    Object.assign(window, { __TAURI__: { core: { invoke: native } } });
    expect(await read()).toEqual(data);
    const plan = await runPlan(data, contract, names, { 甲: 1 }, "quote");
    expect(plan.kind).toBe("eval");
    expect(plan.coals.map(c => c.name)).toEqual(["甲"]);
    expect(plan.result).toEqual(result);
  });
  it("浏览器独立打开时提示使用桌面程序", async () => {
    await expect(invoke("read")).rejects.toThrow("桌面程序");
  });
});

it("按显式分析编号为估价、实价与固定配比传入岩相实测值，未关联和缺测保留缺失", () => {
  const a = { analysis_id: "TEST-ENGINE-A", sample_name: "甲", sample_date: "2000-01-01", coal_use: "待定",
    rran: 1.0, petro_sd: 0.1, rmax: 1.1 };
  const b = { ...a, analysis_id: "TEST-ENGINE-B", rran: 1.2, petro_sd: null, rmax: null };
  const source = { ...data, assays: [a, b], coals: data.coals.map(c => ({
    ...c, assay_analysis_id: c.name === "甲" ? null : c.name === "乙" ? "TEST-ENGINE-A" : "TEST-ENGINE-B", fob: 1000,
  })) };
  for (const mode of ["quote", "estimate"] as const) {
    for (const ratios of [null, { 甲: 1, 乙: 2, 丙: 3 }]) {
      const { request } = preparePlan(source, contract, names, ratios, mode);
      const records = mode === "quote" ? request.coals : request.price_factor!.extra_coals!;
      expect(records[0].props.rran).toBeUndefined();
      expect(records[0].props.petro_sd).toBeUndefined();
      expect(records[0].props.petro).toBe(.01);
      expect(records[1].props).toMatchObject({ petro: .01, rran: 1.0, petro_sd: 0.1, rmax: 1.1, S: sample.S });
      expect(records[2].props.petro).toBe(.01);
      expect(records[2].props.rran).toBe(1.2);
      expect(records[2].props.petro_sd).toBeUndefined();
      expect(records[2].props.rmax).toBeUndefined();
    }
  }
});
