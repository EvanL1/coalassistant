// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BlendResult } from "../types";
import { type CoalRow, type Plan, type Snapshot } from "./types";
import Workspace from "./Workspace";
import { PlanView } from "./PlanView";

const mock = vi.hoisted(() => ({ read: vi.fn(), invoke: vi.fn(), solve: vi.fn() }));
vi.mock("./api", () => ({ read: mock.read, invoke: mock.invoke }));
vi.mock("./engine", () => ({ runPlan: mock.solve }));

const first: CoalRow = {
  name: "示例甲矿", id: 1, assay_analysis_id: null, enabled: true, archived: false, coal_type: "焦煤", form: "精煤", province: null,
  city: null, county: null, S: 1, A: 10, V: 20, G: 80, Y: 15, petro: .1, CSR: 65, M: 5, fob: 1800, frt: 70,
};
const second = { ...first, id: 2, name: "示例乙矿", fob: 1900 };
const mk = (): Snapshot => ({
  path: "C:\\煤库\\现场.sqlite", coals: [{ ...first }, { ...second }, { ...first, id: 3, name: "示例停用矿", archived: true, enabled: false }],
  contract: { name: "本月合同", tons: 10000, specs: [{ indicator: "S", direction: "Upper", max: 1.3 }] },
  assays: [], history: [], price_factor: { adjusts: [] },
});
let db: Snapshot;
beforeEach(() => {
  vi.resetAllMocks(); db = mk();
  mock.read.mockImplementation(async () => structuredClone(db));
  mock.invoke.mockImplementation(async (cmd, args) => {
    switch (cmd) {
      case "save_coal": {
        const changed = { ...args.coal, id: args.coal.id ?? 4 } as CoalRow;
        db.coals = args.previous ? db.coals.map(c => c.id === changed.id ? changed : c) : [...db.coals, changed];
        break;
      }
      case "save_contract": db.contract = args.contract; break;
      case "open_database": db = mk(); db.path = "D:\\备份.sqlite"; return structuredClone(db);
    }
    return undefined;
  });
  mock.solve.mockImplementation(async (source: Snapshot, contract: Snapshot["contract"], names: string[], ratios: Record<string,number> | null, mode: Plan["mode"]) => {
    const rate = ratios ? 1900 : 1800;
    const result: BlendResult = { ok: true, recipe: { 示例甲矿: 1 }, orders: [{ coal: "示例甲矿", ratio: 1, tons: contract.tons }],
      cost: { fob_per_ton: rate, frt_per_ton: 0, cif_per_ton: rate, total_cif: rate * contract.tons },
      indicator_check: [{ indicator: "S", label_zh: "硫", status: "Pass", binding: false, value: 1.25, evaluated_value: 1.25, judged_value: 1.2 }],
      warnings: [] };
    return { contract, mode, kind: ratios ? "eval" : "solve", ratios, coals: source.coals.filter(c => names.includes(c.name)), result } satisfies Plan;
  });
});
afterEach(cleanup);
const btn = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const click = (name: string) => fireEvent.click(btn(name));
function change(label: string, value: string) { fireEvent.change(screen.getByLabelText(label), { target: { value } }); }
async function ready() {
  render(<Workspace/>);
  await screen.findByText(db.path, { exact: false });
}
async function idle() { await waitFor(() => expect(btn("打开数据库…").disabled).toBe(false)); }

it("煤库编辑、冲突保留草稿、新增、停用与打开数据库", async () => {
  await ready();
  fireEvent.doubleClick(screen.getByRole("cell", { name: "示例甲矿" }));
  change("硫 %", "1.55");
  expect(btn("配煤计算").disabled).toBe(true);
  mock.invoke.mockRejectedValueOnce(new Error("这行煤已被修改"));
  click("保存修改");
  await screen.findByRole("alert");
  expect((screen.getByLabelText("硫 %") as HTMLInputElement).value).toBe("1.55");
  click("关闭提示"); click("保存修改");
  await idle();
  expect(db.coals[0].S).toBe(1.55);
  click("新增煤");
  expect((screen.getByLabelText("单煤岩相规格（计价）") as HTMLInputElement).value).toBe("");
  change("煤名", "示例新增矿批次"); change("运费", "60"); click("保存修改"); await idle();
  change("搜索煤库", "示例新增矿");
  const row = await screen.findByRole("cell", { name: "示例新增矿批次" });
  fireEvent.doubleClick(row); change("煤库状态", "0"); click("保存修改"); await idle();
  expect(db.coals.find(c => c.name === "示例新增矿批次")?.enabled).toBe(false);
  expect(screen.queryByRole("button", { name: "备份数据库…" })).toBeNull();
  expect(screen.queryByRole("button", { name: "删除" })).toBeNull();
  click("打开数据库…"); await screen.findByText(/D:.*备份.sqlite/);
});
it("从煤库改价，按同一价格口径比较手工配方与最低成本", async () => {
  await ready();
  expect(within(screen.getByRole("navigation")).getAllByRole("button").map(b => b.textContent)).toEqual(["煤炭数据库", "配煤计算"]);
  fireEvent.doubleClick(screen.getByRole("cell", { name: "示例甲矿" }));
  change("出厂价", "1820"); change("运费", "48"); click("保存修改"); await idle();
  click("配煤计算"); click("编辑合同");
  change("采购吨数", "5000"); change("硫上限", "1.2"); click("保存合同"); await idle(); click("收起合同");
  expect(db.contract.tons).toBe(5000);
  change("价格口径", "quote");
  click("求最低成本"); await screen.findByText("配煤清单");
  change("示例甲矿铲数", "2"); change("示例乙矿铲数", "3");
  click("按铲数验算"); await screen.findByText(/整单相差/);
  expect(mock.solve.mock.lastCall?.slice(2)).toEqual([["示例甲矿","示例乙矿"], { 示例甲矿: 2, 示例乙矿: 3 }, "quote"]);
  expect(mock.solve.mock.lastCall?.[0].coals[0]).toMatchObject({ fob: 1820, frt: 48 });
  for (const name of ["采用此方案", "导出采购单", "示例甲矿录入报价"]) {
    expect(screen.queryByRole("button", { name })).toBeNull();
  }
  change("价格口径", "estimate");
  expect(screen.queryByText(/整单相差/)).toBeNull();
  change("价格口径", "quote");
  change("示例甲矿铲数", "4");
  expect(screen.queryByText(/整单相差/)).toBeNull();
  expect(screen.getByText(/输入已变化/)).toBeTruthy();
  change("查看方案", "solve-quote");
  expect(screen.queryByText(/整单相差/)).toBeNull();
  expect(screen.getByText(/按铲验算的输入已变化/)).toBeTruthy();
});
it("发现外部更名时保留铲数并提示重新填写", async () => {
  await ready(); click("配煤计算");
  change("示例甲矿铲数", "2"); change("示例乙矿铲数", "-1"); click("按铲数验算");
  await screen.findByText(/示例乙矿.*非负数/); expect(mock.solve).not.toHaveBeenCalled();
  change("示例乙矿铲数", "3"); click("按铲数验算"); await idle();
  db.coals[1].name = "外部更名";
  click("按铲数验算"); await screen.findByText(/示例乙矿.*已更名/);
  expect(mock.solve).toHaveBeenCalledTimes(1);
  click("清除铲数"); click("按铲数验算"); await screen.findByText(/请勾选参与本单/);
});
it("初次读取失败可直接打开已有数据库", async () => {
  mock.read.mockRejectedValueOnce(Error("数据库不可用"));
  render(<Workspace/>); await screen.findByRole("alert"); click("打开数据库…");
  await waitFor(() => expect(within(screen.getByRole("region", { name: "煤炭数据库" })).getByText("示例甲矿")).toBeTruthy());
});

it("显式切换同名送检批次、查看实测值，并清空关联", async () => {
  const a = { analysis_id: "TEST-DESKTOP-A", sample_name: "示例甲矿", sample_date: "2000-01-01", coal_use: "焦煤",
    rran: 1, petro_sd: 0.05, rmax: 1.1 };
  db.assays = [a, { ...a, analysis_id: "TEST-DESKTOP-B", petro_sd: null, rmax: null }];
  await ready();
  fireEvent.doubleClick(screen.getByRole("cell", { name: "示例甲矿" }));
  expect((screen.getByLabelText("化验批次") as HTMLSelectElement).value).toBe("");
  change("化验批次", "TEST-DESKTOP-A");
  expect((screen.getByLabelText("单煤岩相规格（计价）") as HTMLInputElement).value).toBe("0.1");
  expect(screen.getByRole("cell", { name: "0.05" })).toBeTruthy();
  click("保存修改"); await idle();
  expect(db.coals[0].assay_analysis_id).toBe("TEST-DESKTOP-A");
  fireEvent.doubleClick(screen.getByRole("cell", { name: "示例甲矿" }));
  change("化验批次", "TEST-DESKTOP-B");
  expect(screen.queryByRole("cell", { name: "0.05" })).toBeNull();
  change("化验批次", "");
  click("保存修改"); await idle();
  expect(db.coals[0].assay_analysis_id).toBeNull();
});

it("岩相缺测、估算界内和超限分别显示对应结论", () => {
  const indicator = { indicator: "petro", label_zh: "岩相", binding: false, value: 0 };
  const plan: Plan = {
    contract: { ...db.contract, specs: [{ indicator: "petro", direction: "Upper", max: 0.13 }] },
    mode: "estimate", kind: "eval", coals: [], ratios: null,
    result: { ok: true, recipe: {}, orders: [], warnings: [], indicator_check: [] },
  };
  for (const [value, status, expected] of [[null, "Unverified", "待实测"], [0.09, "Unverified", "界内（估算）"], [0.2, "Fail", "未达标"]] as const) {
    plan.result.indicator_check = [{ ...indicator, evaluated_value: value, judged_value: value, status,
      method: value == null ? "Unavailable" : "ReflectanceDistribution" }];
    const view = render(<PlanView plan={plan}/>);
    expect(view.getByRole("cell", { name: expected })).toBeTruthy();
    expect(view.queryByRole("cell", { name: "达标" })).toBeNull();
    view.unmount();
  }
});

it("岩相估算高于合同线、低于拒收线时显示按条款计价", () => {
  const plan: Plan = {
    contract: { ...db.contract, specs: [{ indicator: "petro", direction: "Upper", max: 0.1,
      enforcement: "Priced", penalty: { reject: 0.25, tiers: [{ width: 0.1, rate: 100 }] } }] },
    mode: "quote", kind: "eval", coals: [], ratios: null,
    result: { ok: true, recipe: {}, orders: [], warnings: [], indicator_check: [{ indicator: "petro", label_zh: "岩相",
      evaluated_value: 0.2, judged_value: 0.2, value: 0.2, slack: -0.1, status: "Unverified",
      binding: false, method: "ReflectanceDistribution", penalty_per_ton: 10 }] },
  };
  render(<PlanView plan={plan}/>);
  expect(screen.getByRole("cell", { name: /按条款计价/ })).toBeTruthy();
  expect(screen.queryByRole("cell", { name: "界内（估算）" })).toBeNull();
});
