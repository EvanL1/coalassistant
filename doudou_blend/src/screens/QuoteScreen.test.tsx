// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { emit, listen } from "../events";
import type { BlendResult, CoalMaster, CoalValue, Spec } from "../types";
import type { CoalPrefs } from "../storage";
import * as storage from "../storage";
import { QuoteScreen } from "./QuoteScreen";
import { TodayScreen } from "./TodayScreen";

const mocks = vi.hoisted(() => ({
  master: vi.fn(), solve: vi.fn(), save: vi.fn(), archive: vi.fn(), latest: vi.fn(), benchmarks: vi.fn(),
  prefs: {} as CoalPrefs, contract: null as Spec[] | null, quantity: 900,
}));
vi.mock("../master_loader", () => ({ loadMaster: mocks.master }));
vi.mock("../backend", () => ({ getBackend: async () => ({ solveJson: mocks.solve, saveHistory: mocks.save }) }));
vi.mock("../quotes", () => ({ archiveQuotes: mocks.archive, fetchLatestQuotes: mocks.latest }));
vi.mock("../benchmarks", async (original) => ({ ...(await original<typeof import("../benchmarks")>()), fetchBenchmarks: mocks.benchmarks }));
vi.mock("../storage", async (original) => {
  const real = await original<typeof import("../storage")>();
  return {
    ...Object.fromEntries(Object.entries(real).map(([key, value]) => [key,
      typeof value === "function" && /^(set|clear|append|add|remove|enable|replace)/.test(key) ? vi.fn(value) : value])),
    getCoalPrefs: () => mocks.prefs, getUserContract: () => mocks.contract,
    getUserCoals: () => [], getQuantity: () => mocks.quantity, getShovelTons: () => 3,
  };
});

const master: CoalMaster = {
  version: "test", updated_at: "2026-10-31", description: "测试煤池",
  default_contract: { name: "测试合同", specs: [] },
  coals: ["甲", "乙", "丙", "丁"].map<CoalMaster["coals"][number]>((name) => ({
    name, status: "verified", coal_type: "主焦煤", form: "精煤", region: "山西",
    props: { S: 0.6, A: 9.8, V: 25, G: 85, Y: 20, petro: 50, CSR: 60, M: 10 },
    // master 里残留的价格 (类型已不允许, 旧数据仍可能带) 不该进精算.
    ...({ fob: 9999, frt: 888 } as object),
  })).concat([
    { name: "停用", status: "archived", props: { S: 1 } },
    { name: "坏指标", status: "verified", props: { S: -1 } },
  ] as CoalMaster["coals"]),
  price_factor: { adjusts: [], benchmarks: [{ name: "基准", price: 2000, props: { S: 0.6 }, date: "2026-10-30" }] },
};
const value = (name: string, blend_value: number): CoalValue => ({
  name, fair: 2000, points: 1000, adjustment: 0, fob: null, gap: null, ratio: null,
  parts: [], missing: [], extrapolated: [], blend_value, benchmark: "基准",
});
function result(price = 2100): BlendResult {
  return {
    ok: true, recipe: { 甲: 0.4, 乙: 0.6 },
    cost: { fob_per_ton: price, frt_per_ton: 0, cif_per_ton: price, total_fob: price * 900, total_frt: 0, total_cif: price * 900 },
    orders: [{ coal: "甲", ratio: 0.4, tons: 360 }, { coal: "乙", ratio: 0.6, tons: 540 }],
    indicator_check: [], warnings: [],
    coal_values: [value("甲", 2000), value("乙", 2000), value("丙", 1850), value("丁", 0)],
  };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
function input(name: string) { return screen.getByLabelText(name) as HTMLInputElement; }
function fill(name: string, value: string) { fireEvent.change(input(name), { target: { value } }); }
function freightBoth() { fill("甲 运费", "0"); fill("乙 运费", "0"); }
function priceBoth() { freightBoth(); fill("甲 出厂价", "2150"); fill("乙 出厂价", "1980"); }
async function open(todayResult = result()) {
  const back = vi.fn();
  const view = render(<QuoteScreen todayResult={todayResult} onBack={back} />);
  await screen.findByLabelText("添加煤");
  return { ...view, back };
}
function add(name: string) { fireEvent.change(screen.getByLabelText("添加煤"), { target: { value: name } }); }

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  sessionStorage.clear();
  mocks.prefs = {};
  mocks.contract = null;
  mocks.quantity = 900;
  mocks.master.mockResolvedValue(structuredClone(master));
  mocks.benchmarks.mockResolvedValue([]);
  mocks.latest.mockResolvedValue(new Map([["甲", { name: "甲", fob: 2150, frt: 80, quoted_on: "2026-10-28" }]]));
  mocks.archive.mockResolvedValue([]);
  mocks.solve.mockResolvedValue(JSON.stringify(result()));
  mocks.save.mockResolvedValue(undefined);
  vi.spyOn(crypto, "randomUUID").mockReturnValue("00000000-0000-4000-8000-000000000001");
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it("网页保持打开时重新核实批次，报告重分类或取不到时不沿用旧测值", async () => {
  const selected = { analysis_id: "TEST-BATCH", coal_use: "原料煤", rran: 1, petro_sd: .04, rmax: 1.1 };
  mocks.prefs = { 甲: { reflectance_assay: selected } };
  let report = { ...selected, rran: 1.2, petro_sd: .08 };
  let connected = true;
  const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(async () => {
    if (!connected) throw new Error("离线");
    return new Response(JSON.stringify([report]), { status: 200 });
  });
  const measured = (call: number, estimated: boolean) => {
    const request = JSON.parse(mocks.solve.mock.calls[call][0]);
    const coals = estimated ? request.price_factor.extra_coals : request.coals;
    return coals.find((c: { name: string }) => c.name === "甲").props;
  };
  const expectMissing = (props: object) => {
    for (const key of ["rran", "petro_sd", "rmax"]) expect(props).not.toHaveProperty(key);
  };
  render(<TodayScreen onNavigate={vi.fn()} />);
  await screen.findByText("今日配方");
  expect(measured(0, true)).toMatchObject({ rran: 1.2, petro_sd: .08 });
  report = { ...report, coal_use: "配煤" };
  await act(async () => { emit("prefs_changed"); });
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(2));
  expectMissing(measured(1, true));

  fireEvent.click(screen.getByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  priceBoth();
  report = { ...report, coal_use: "原料煤", rran: 1.3 };
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("region", { name: "精算结果" });
  expect(measured(2, false)).toMatchObject({ rran: 1.3 });
  expect(mocks.archive.mock.lastCall?.[1].find((c: { name: string }) => c.name === "甲").props.rran).toBe(1.3);

  for (const lookup of ["reclassified", "failed"]) {
    report = { ...report, coal_use: "配煤" };
    connected = lookup === "reclassified";
    fill("甲 运费", connected ? "50" : "51");
    fireEvent.click(screen.getByRole("button", { name: "精算" }));
    await screen.findByRole("region", { name: "精算结果" });
    expectMissing(measured(mocks.solve.mock.calls.length - 1, false));
    expectMissing(mocks.archive.mock.lastCall?.[1].find((c: { name: string }) => c.name === "甲").props);
  }
  expect(fetch).toHaveBeenCalledWith("/api/coal-assays", expect.objectContaining({ cache: "no-store" }));
});

it("默认煤按今日配方用量排序, 只可加启用有效煤, 能移除", async () => {
  await open();
  expect(screen.getAllByLabelText(/ 出厂价$/).map((el) => el.getAttribute("aria-label"))).toEqual(["乙 出厂价", "甲 出厂价"]);
  expect(screen.queryByRole("option", { name: "停用" })).toBeNull();
  expect(screen.queryByRole("option", { name: "坏指标" })).toBeNull();
  add("丙");
  expect(input("丙 出厂价")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "去掉 丙" }));
  expect(screen.queryByLabelText("丙 出厂价")).toBeNull();
});

it("输入始终为空, 最近询价只作 placeholder, 返回再进也为空", async () => {
  const view = await open();
  await waitFor(() => expect(input("甲 出厂价").placeholder).toBe("上次 2150 (10-28)"));
  expect(input("甲 出厂价").value).toBe("");
  expect(input("甲 运费").value).toBe("");
  expect(input("甲 运费").placeholder).toBe("上次 80 (10-28)");
  priceBoth();
  // 没返回就切走页签会留草稿 (见下方草稿用例); 这里验的是点了返回之后
  fireEvent.click(screen.getByRole("button", { name: "← 返回今日" }));
  view.unmount();
  await open();
  expect(input("甲 出厂价").value).toBe("");
});

it("少于两种有效出厂价不能发请求", async () => {
  await open();
  expect((screen.getByRole("button", { name: "精算" }) as HTMLButtonElement).disabled).toBe(true);
  fill("甲 出厂价", "2150");
  fill("乙 出厂价", "0");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  expect(mocks.solve).not.toHaveBeenCalled();
  expect(mocks.archive).not.toHaveBeenCalled();
  // 填了 0 是填错, 先指出来; 清掉后才回到"至少填两种"
  expect(screen.getByText("先改正: 乙 出厂价")).toBeTruthy();
  fill("乙 出厂价", "");
  expect(screen.getByText("至少填两种煤的出厂价和运费")).toBeTruthy();
});

it("阈值只显示给未入选且 blend_value 为有限正数的煤", async () => {
  const today = result();
  today.coal_values!.push(value("不存在", Infinity));
  await open(today);
  expect(screen.queryByText(/按今日出厂估价，低于/)).toBeNull();
  add("丙"); add("丁");
  expect(screen.getAllByText(/按今日出厂估价，低于/)).toHaveLength(1);
  expect(screen.getByText("按今日出厂估价，低于 1850 元/吨才可能入选")).toBeTruthy();
});

it("报价偏离超过 30% 提示高低, 不拦精算", async () => {
  await open();
  fill("甲 出厂价", "2600");
  expect(screen.queryByText(/请核对/)).toBeNull();
  freightBoth(); fill("甲 出厂价", "2800"); fill("乙 出厂价", "1200");
  expect(screen.getByText("比今日估价高 40%, 请核对")).toBeTruthy();
  expect(screen.getByText("比今日估价低 40%, 请核对")).toBeTruthy();
  expect((screen.getByRole("button", { name: "精算" }) as HTMLButtonElement).disabled).toBe(false);
});

it("精算与存档只带本次填价煤和实际指标, 不读旧价格、不改煤池", async () => {
  mocks.prefs = { 甲: { fob_override: 1, frt_override: 2 } } as unknown as CoalPrefs;
  await open();
  add("丙");
  priceBoth(); fill("甲 运费", "80");
  fireEvent.click(screen.getByRole("button", { name: "改这批指标 甲" }));
  expect(screen.getAllByLabelText(/^甲 (S|A|V|G|Y|petro|CSR|M)$/)).toHaveLength(8);
  fill("甲 S", "1.1");
  expect(screen.getByText("S 已改")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(1));
  const request = JSON.parse(mocks.solve.mock.calls[0][0]);
  expect(request.coals.map((c: { name: string; fob: number; frt: number }) => [c.name, c.fob, c.frt])).toEqual([["乙", 1980, 0], ["甲", 2150, 80]]);
  expect(request.coals[1].props.S).toBe(1.1);
  expect(request.price_factor.extra_coals).toEqual([]);
  expect(request.price_factor.estimate_unpriced).toBe(false);
  expect(request.total_quantity).toBe(900);
  expect(request.shovel_tons).toBe(3);
  const archived = mocks.archive.mock.calls[0][1];
  expect(archived.map((c: { name: string }) => c.name)).toEqual(["乙", "甲"]);
  expect(archived[1]).toMatchObject({ fob: 2150, frt: 80, props: { S: 1.1, A: 9.8 }, changed: ["S"] });
  expect(master.coals[0].props.S).toBe(0.6);
});

it("空指标沿用煤池值; 非数字指标提示并禁止精算, 指明哪种煤哪一项", async () => {
  await open(); priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "改这批指标 甲" }));
  fill("甲 S", ""); fill("甲 A", "abc");
  expect(screen.getByText("请输入数字, 例如 65.3")).toBeTruthy();
  expect(screen.getByText(/甲 灰/, { selector: ".quote-actionbar-text" })).toBeTruthy();
  expect((screen.getByRole("button", { name: "精算" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  expect(mocks.archive).not.toHaveBeenCalled();
  fill("甲 A", "");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.archive).toHaveBeenCalled());
  expect(mocks.archive.mock.calls[0][1][1]).toMatchObject({ props: { S: 0.6, A: 9.8 }, changed: [] });
});

it("运费非法时明确提示并禁用精算", async () => {
  await open(); priceBoth(); fill("甲 运费", "-1");
  expect(screen.getByText(/运费须/)).toBeTruthy();
  expect((screen.getByRole("button", { name: "精算" }) as HTMLButtonElement).disabled).toBe(true);
});

it("存档未完成或失败都不阻塞结果, 对比只列本批煤", async () => {
  const archive = deferred<[]>(); mocks.archive.mockReturnValue(archive.promise);
  const solved = result();
  solved.coal_values = [
    { ...value("甲", 2000), fob: 2150, gap: 150 },
    { ...value("乙", 2000), fob: 1980, gap: -20 }, value("丙", 1850),
  ];
  mocks.solve.mockResolvedValue(JSON.stringify(solved));
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const table = await screen.findByRole("table", { name: "报价对比" });
  expect(within(table).getByText("高 150 元")).toBeTruthy();
  expect(within(table).getByText("低 20 元")).toBeTruthy();
  expect(within(table).queryByText("丙")).toBeNull();
  expect(screen.getByText("混合指标")).toBeTruthy();
  expect(screen.getByText("精算配方")).toBeTruthy();
  await act(async () => archive.reject(new Error("数据库尚未配置")));
  expect(await screen.findByText("询价未存档: 数据库尚未配置")).toBeTruthy();
  expect(screen.getByRole("table", { name: "报价对比" })).toBeTruthy();
});

it("无基准时不把本批报价反推的 fair 和 gap 当作估价对比", async () => {
  const solved = result();
  solved.coal_values = [
    { ...value("甲", 2500), benchmark: undefined, fob: 2000, fair: 2500, gap: -500 },
    { ...value("乙", 2500), benchmark: undefined, fob: 3000, fair: 2500, gap: 500 },
  ];
  mocks.solve.mockResolvedValue(JSON.stringify(solved));
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const table = await screen.findByRole("table", { name: "报价对比" });
  expect(within(table).getByText("2000")).toBeTruthy();
  expect(within(table).getByText("3000")).toBeTruthy();
  expect(within(table).queryByText("2500")).toBeNull();
  expect(within(table).queryByText(/500 元/)).toBeNull();
  expect(within(table).getAllByText("—")).toHaveLength(4);
});

it("不可行时保留具体剔煤提示, 方便补齐指标后重算", async () => {
  mocks.solve.mockResolvedValue(JSON.stringify({ ...result(), ok: false, cost: null, orders: [], recipe: {},
    reason: "无可用煤", warnings: ["剔除 甲: 缺指标 胶质", "剔除 乙: 缺指标 胶质"],
  }));
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  expect(await screen.findByText("无可用煤")).toBeTruthy();
  expect(screen.getByText("剔除 甲: 缺指标 胶质")).toBeTruthy();
  expect(screen.getByText("剔除 乙: 缺指标 胶质")).toBeTruthy();
  expect(mocks.archive).toHaveBeenCalledTimes(1);
});

it("求解等待和不可行都照常存档", async () => {
  const solve = deferred<string>(); mocks.solve.mockReturnValue(solve.promise);
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.archive).toHaveBeenCalledTimes(1));
  await act(async () => solve.resolve(JSON.stringify({ ...result(), ok: false, cost: null, reason: "测试约束冲突", orders: [], recipe: {} })));
  expect(await screen.findByText("测试约束冲突")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "保存到历史" })).toBeNull();
});

it("乱序求解只显示最新, 同会话重复存档仍用同一个 batchId", async () => {
  const first = deferred<string>(); const second = deferred<string>();
  mocks.solve.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(1));
  fill("甲 出厂价", "2180");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(2));
  await act(async () => second.resolve(JSON.stringify(result(2200))));
  await act(async () => first.resolve(JSON.stringify(result(1000))));
  expect(screen.getByText("2200", { selector: ".cost-int" })).toBeTruthy();
  expect(screen.queryByText("1000", { selector: ".cost-int" })).toBeNull();
  expect(mocks.archive).toHaveBeenCalledTimes(2);
  expect(mocks.archive.mock.calls.map((call) => call[0])).toEqual(Array(2).fill("00000000-0000-4000-8000-000000000001"));
});

it("连续精算按点击顺序存档, 旧存档失败不覆盖新反馈", async () => {
  const first = deferred<[]>(); mocks.archive.mockReturnValueOnce(first.promise);
  await open(); priceBoth(); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("table", { name: "报价对比" });
  fill("甲 出厂价", "2180"); fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("table", { name: "报价对比" });
  expect(mocks.archive).toHaveBeenCalledTimes(1);
  await act(async () => first.reject(new Error("旧请求失败")));
  await waitFor(() => expect(mocks.archive).toHaveBeenCalledTimes(2));
  expect(mocks.archive.mock.calls[1][1][1].fob).toBe(2180);
  expect(screen.queryByText(/旧请求失败/)).toBeNull();
});

it("精算只给配方与报价对比, 不提供保存入口", async () => {
  await open();
  priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("table", { name: "报价对比" });
  expect(screen.queryByRole("button", { name: /保存/ })).toBeNull();
  expect(mocks.save).not.toHaveBeenCalled();
});

it("返回调用 onBack", async () => {
  const { back } = await open();
  fireEvent.click(screen.getByRole("button", { name: "← 返回今日" }));
  expect(back).toHaveBeenCalledTimes(1);
});

it("精算与改指标不写 localStorage 或 storage, 不触发云同步事件", async () => {
  localStorage.setItem("保留", "原值");
  const before = { ...localStorage };
  const sync = vi.fn(); const stopListening = listen(["prefs_changed"], sync);
  await open(); priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "改这批指标 甲" })); fill("甲 S", "1.2");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("table", { name: "报价对比" });
  expect({ ...localStorage }).toEqual(before);
  for (const [name, fn] of Object.entries(storage)) {
    if (/^(set|clear|append|add|remove|enable|replace)/.test(name) && vi.isMockFunction(fn)) expect(fn).not.toHaveBeenCalled();
  }
  expect(sync).not.toHaveBeenCalled();
  stopListening();
});

it("今日入口打开精算页, 返回仍保留原估价结果", async () => {
  render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  expect(screen.queryByText("今日配煤")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "← 返回今日" }));
  expect(screen.getByText("今日配煤")).toBeTruthy();
  expect(screen.getByText("2100", { selector: ".cost-int" })).toBeTruthy();
  expect(mocks.solve).toHaveBeenCalledTimes(1);
});

it("今日不可行也有询价入口, 重算时禁用", async () => {
  mocks.solve.mockResolvedValueOnce(JSON.stringify({ ...result(), ok: false, cost: null, reason: "测试不可行" }));
  render(<TodayScreen onNavigate={vi.fn()} />);
  const entry = await screen.findByRole("button", { name: "询价精算" }) as HTMLButtonElement;
  expect(entry.disabled).toBe(false);
  mocks.solve.mockReturnValue(new Promise(() => {}));
  fireEvent.click(screen.getByRole("button", { name: "重试" }));
  expect(entry.disabled).toBe(true);
});

it("精算页开着时今日页后台重算失败, 已填的报价不丢", async () => {
  render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  fill("甲 出厂价", "2150");
  mocks.solve.mockRejectedValueOnce(new Error("网络断了"));
  await act(async () => {
    emit("prefs_changed");
  });
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(2));
  await act(async () => {});
  expect(screen.queryByText(/网络断了/)).toBeNull();
  expect(input("甲 出厂价").value).toBe("2150");
});

it("差额四舍五入到 0 元时显示持平, 不写高 0 元", async () => {
  const solved = result();
  solved.coal_values = [
    { ...value("甲", 2000), fob: 2000.3, gap: 0.3 },
    { ...value("乙", 2000), fob: 1999.6, gap: -0.4 },
  ];
  mocks.solve.mockResolvedValue(JSON.stringify(solved));
  await open();
  priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const table = await screen.findByRole("table", { name: "报价对比" });
  expect(within(table).getAllByText("持平")).toHaveLength(2);
  expect(within(table).queryByText(/[高低] 0 元/)).toBeNull();
});

it("操作条显示已填几种煤, 算完滚到精算结果", async () => {
  const scroll = vi.fn();
  Element.prototype.scrollIntoView = scroll;
  await open();
  expect(screen.getByText("至少填两种煤的出厂价和运费")).toBeTruthy();
  priceBoth();
  expect(screen.getByText("已填 2 种煤的出厂价和运费")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const section = await screen.findByRole("region", { name: "精算结果" });
  await waitFor(() => expect(scroll).toHaveBeenCalled());
  expect(scroll.mock.contexts[0]).toBe(section);
});

it("全角数字、价格千分位、指标里的逗号小数点都认", async () => {
  await open();
  freightBoth(); fill("甲 出厂价", "２,１５０"); fill("乙 出厂价", "1980");
  fireEvent.click(screen.getByRole("button", { name: "改这批指标 甲" }));
  fill("甲 S", "1,1");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.solve).toHaveBeenCalledTimes(1));
  const request = JSON.parse(mocks.solve.mock.calls[0][0]);
  const jia = request.coals.find((c: { name: string }) => c.name === "甲");
  expect(jia.fob).toBe(2150);
  expect(jia.props.S).toBe(1.1);
});

it("出厂价认不出时提示例子, 禁用精算并指明哪种煤哪一项", async () => {
  await open(); priceBoth(); fill("甲 出厂价", "21五0");
  expect(screen.getByText("请输入数字, 例如 2050")).toBeTruthy();
  expect(screen.getByText(/甲 出厂价/, { selector: ".quote-actionbar-text" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  expect(mocks.solve).not.toHaveBeenCalled();
});

it("只填运费没填出厂价时提示这种煤不参与", async () => {
  await open(); add("丙"); fill("丙 运费", "80");
  expect(screen.getByText("没填出厂价, 这种煤不参与")).toBeTruthy();
});

it("运费待询的煤不进精算，存档保留出厂价与空运费", async () => {
  await open(); priceBoth(); fill("乙 运费", "");
  expect(screen.getByText("运费待询")).toBeTruthy();
  expect((screen.getByRole("button", { name: "精算" }) as HTMLButtonElement).disabled).toBe(true);
  add("丙"); fill("丙 出厂价", "2200"); fill("丙 运费", "51");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const section = await screen.findByRole("region", { name: "精算结果" });
  expect(within(section).getByText("乙：运费待询，未参与精算")).toBeTruthy();
  expect(JSON.parse(mocks.solve.mock.calls[0][0]).coals.map((c: { name: string; frt: number }) => [c.name, c.frt])).toEqual([["甲", 0], ["丙", 51]]);
  expect(mocks.archive.mock.calls[0][1]).toContainEqual(expect.objectContaining({ name: "乙", fob: 1980, frt: null }));
});

it("结果页对明显低于今日估价的报价给警告, 不拦精算", async () => {
  await open(); freightBoth(); fill("甲 出厂价", "2150"); fill("乙 出厂价", "1200");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const section = await screen.findByRole("region", { name: "精算结果" });
  expect(within(section).getByText(/乙 报价比今日估价低 40%/)).toBeTruthy();
  expect(within(section).queryByText(/甲 报价比今日估价/)).toBeNull();
  expect(mocks.solve).toHaveBeenCalledTimes(1);
});

it("精算结果没凑成整铲时提示", async () => {
  await open(); priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  const section = await screen.findByRole("region", { name: "精算结果" });
  expect(within(section).getByText(/这次没凑成整铲 \(一铲 3 吨\)/)).toBeTruthy();
});

it("没点精算就切走页签, 回来接着填; 同一批 batchId", async () => {
  const first = render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  fill("甲 出厂价", "2150"); fill("乙 运费", "60");
  first.unmount();
  vi.mocked(crypto.randomUUID).mockReturnValue("00000000-0000-4000-8000-000000000002");

  render(<TodayScreen onNavigate={vi.fn()} />);
  await screen.findByLabelText("添加煤");
  expect(input("甲 出厂价").value).toBe("2150");
  expect(input("乙 运费").value).toBe("60");
  fill("乙 出厂价", "1980"); fill("甲 运费", "0");
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await waitFor(() => expect(mocks.archive).toHaveBeenCalledTimes(1));
  expect(mocks.archive.mock.calls[0][0]).toBe("00000000-0000-4000-8000-000000000001");
});

it("精算请求失败不清草稿, 切走再进报价还在", async () => {
  mocks.solve
    // 第一次是今日页自己的求解, 第二次才是精算.
    .mockResolvedValueOnce(JSON.stringify(result()))
    .mockRejectedValueOnce(new Error("断网"));
  const first = render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByText(/精算失败/);
  first.unmount();

  render(<TodayScreen onNavigate={vi.fn()} />);
  await screen.findByLabelText("添加煤");
  expect(input("甲 出厂价").value).toBe("2150");
  expect(input("乙 出厂价").value).toBe("1980");
});

it("出厂价敲到一半 (末尾逗号) 不闪红, 失焦才报", async () => {
  await open();
  fill("甲 出厂价", "2150,");
  expect(screen.queryByText("请输入数字, 例如 2050")).toBeNull();
  expect(screen.queryByText(/先改正/)).toBeNull();

  fireEvent.blur(input("甲 出厂价"));
  expect(screen.getByText("请输入数字, 例如 2050")).toBeTruthy();
  expect(screen.getByText(/先改正: 甲 出厂价/)).toBeTruthy();
});

it("精算后草稿清掉, 再进今日页回到估价结果", async () => {
  const first = render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  priceBoth();
  fireEvent.click(screen.getByRole("button", { name: "精算" }));
  await screen.findByRole("region", { name: "精算结果" });
  first.unmount();

  render(<TodayScreen onNavigate={vi.fn()} />);
  expect(await screen.findByText("今日配煤")).toBeTruthy();
});

it("返回今日后草稿清掉, 再进精算页输入为空", async () => {
  const first = render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  fill("甲 出厂价", "2150");
  fireEvent.click(screen.getByRole("button", { name: "← 返回今日" }));
  first.unmount();

  render(<TodayScreen onNavigate={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: "询价精算" }));
  await screen.findByLabelText("添加煤");
  expect(input("甲 出厂价").value).toBe("");
});
