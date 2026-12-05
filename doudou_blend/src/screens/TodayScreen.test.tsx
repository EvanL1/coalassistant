// @vitest-environment jsdom

import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emit } from "../events";
import type { BlendResult, CoalMaster } from "../types";
import type { CoalPrefs } from "../storage";
import { setPenaltyTemplate } from "../penaltyStorage";
import { TodayScreen } from "./TodayScreen";

const mocks = vi.hoisted(() => ({
  getBackend: vi.fn(),
  loadMaster: vi.fn(),
  setQuantity: vi.fn(),
  writeText: vi.fn(),
  fetchBenchmarks: vi.fn(),
  fetchMcci: vi.fn(),
  quantity: { value: 3_700 },
  coalPrefs: { value: {} as CoalPrefs },
  userContract: { value: null as import("../types").Spec[] | null },
}));

vi.mock("../benchmarks", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../benchmarks")>()),
  fetchBenchmarks: mocks.fetchBenchmarks,
}));

vi.mock("../mcci", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../mcci")>()),
  fetchMcci: mocks.fetchMcci,
}));

vi.mock("../backend", () => ({
  getBackend: mocks.getBackend,
}));

vi.mock("../master_loader", () => ({
  loadMaster: mocks.loadMaster,
}));

vi.mock("../storage", () => ({
  getCoalPrefs: () => mocks.coalPrefs.value,
  getQuantity: () => mocks.quantity.value,
  getShovelTons: () => 3,
  getUserContract: () => mocks.userContract.value,
  getUserCoals: () => [],
  setQuantity: mocks.setQuantity,
}));

/** 估价参数: 单煤不带报价, 煤价一律按它估. */
const basePriceFactor = {
  adjusts: [
    {
      indicator: "S",
      direction: "Upper" as const,
      base: 1.3,
      premium_rate: 150,
      discount_rate: 250,
    },
  ],
};

const master: CoalMaster = {
  version: "test",
  updated_at: "2026-07-17",
  description: "测试数据",
  default_contract: {
    name: "默认测试合同",
    specs: [],
  },
  coals: [
    {
      name: "测试煤",
      status: "verified",
      props: { S: 0.5 },
    },
  ],
  price_factor: basePriceFactor,
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function makeResult(cif: number, quantity: number): BlendResult {
  return {
    ok: true,
    recipe: { 测试煤: 1 },
    cost: {
      fob_per_ton: cif - 100,
      frt_per_ton: 100,
      cif_per_ton: cif,
      total_fob: (cif - 100) * quantity,
      total_frt: 100 * quantity,
      total_cif: cif * quantity,
      purchase_adjust_per_ton: 0,
      penalty_per_ton: 0,
      net_per_ton: cif,
      total_purchase_adjust: 0,
      total_penalty: 0,
      total_net: cif * quantity,
    },
    orders: [
      {
        coal: "测试煤",
        ratio: 1,
        tons: quantity,
        cif_amount: cif * quantity,
        cif_eff_per_ton: cif,
      },
    ],
    indicator_check: [],
    warnings: [],
    quality_status: "Estimated",
  };
}

afterEach(() => {
  cleanup();
});

beforeEach(() => {
  mocks.fetchMcci.mockResolvedValue([]);
  mocks.quantity.value = 3_700;
  mocks.coalPrefs.value = {};
  mocks.userContract.value = null;
  localStorage.clear();
  sessionStorage.clear();
  mocks.getBackend.mockReset();
  mocks.loadMaster.mockReset();
  mocks.setQuantity.mockReset();
  mocks.writeText.mockReset();
  mocks.setQuantity.mockImplementation((quantity: number) => {
    mocks.quantity.value = quantity;
  });
  mocks.loadMaster.mockResolvedValue(master);
  mocks.writeText.mockResolvedValue(undefined);
  mocks.fetchBenchmarks.mockReset();
  mocks.fetchBenchmarks.mockResolvedValue([]);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: mocks.writeText },
  });
});

describe("TodayScreen 求解快照", () => {
  it("并发求解乱序完成时只展示最后一次结果", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const backend = {
      solveJson: vi
        .fn()
        .mockImplementationOnce(() => first.promise)
        .mockImplementationOnce(() => second.promise),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await waitFor(() => expect(backend.solveJson).toHaveBeenCalledTimes(1));

    act(() => {
      emit("prefs_changed");
    });
    await waitFor(() => expect(backend.solveJson).toHaveBeenCalledTimes(2));

    await act(async () => {
      second.resolve(JSON.stringify(makeResult(1_200, 3_700)));
      await second.promise;
    });
    await waitFor(() =>
      expect(screen.getByText("1200", { selector: ".cost-int" })).toBeTruthy(),
    );

    await act(async () => {
      first.resolve(JSON.stringify(makeResult(1_000, 3_700)));
      await first.promise;
    });

    expect(screen.getByText("1200", { selector: ".cost-int" })).toBeTruthy();
    expect(screen.queryByText("1000", { selector: ".cost-int" })).toBeNull();
  });

  it("吨数重算完成前禁止旧结果操作，完成后保存和导出都使用新快照", async () => {
    const refreshed = deferred<string>();
    const backend = {
      solveJson: vi
        .fn()
        .mockResolvedValueOnce(JSON.stringify(makeResult(1_000, 3_700)))
        .mockImplementationOnce(() => refreshed.promise),
      saveHistory: vi.fn().mockResolvedValue(undefined),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("1000", { selector: ".cost-int" });

    const quantityInput = screen.getByLabelText("采购总吨数");
    fireEvent.change(quantityInput, { target: { value: "5000" } });
    const exportButton = screen.getByRole("button", { name: "导出订单" });
    const saveButton = screen.getByRole("button", { name: "保存方案" });
    expect((exportButton as HTMLButtonElement).disabled).toBe(true);
    expect((saveButton as HTMLButtonElement).disabled).toBe(true);

    fireEvent.blur(quantityInput);
    fireEvent.click(exportButton);
    fireEvent.click(saveButton);
    await waitFor(() => expect(backend.solveJson).toHaveBeenCalledTimes(2));
    expect(mocks.writeText).not.toHaveBeenCalled();
    expect(backend.saveHistory).not.toHaveBeenCalled();

    const request = JSON.parse(
      backend.solveJson.mock.calls[1][0] as string,
    ) as { total_quantity: number };
    expect(request.total_quantity).toBe(5_000);

    await act(async () => {
      refreshed.resolve(JSON.stringify(makeResult(980, 5_000)));
      await refreshed.promise;
    });
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "导出订单" }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );

    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));
    expect(mocks.writeText.mock.calls[0][0]).toContain("总量 5000 吨");

    const currentSaveButton = screen.getByRole("button", { name: "保存方案" });
    fireEvent.click(currentSaveButton);
    fireEvent.click(currentSaveButton);
    await waitFor(() => expect(backend.saveHistory).toHaveBeenCalledTimes(1));
    expect(backend.saveHistory.mock.calls[0][2]).toBe(5_000);
  });

  it("吨数未变化时 blur 不会发起无意义重算或拦截导出", async () => {
    const backend = {
      solveJson: vi.fn().mockResolvedValue(
        JSON.stringify(makeResult(1_000, 3_700)),
      ),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("1000", { selector: ".cost-int" });

    fireEvent.blur(screen.getByLabelText("采购总吨数"));
    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));

    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));
    expect(backend.solveJson).toHaveBeenCalledTimes(1);
  });

  it("导出等待期间卸载，不会在卸载后新建反馈定时器", async () => {
    const clipboard = deferred<void>();
    mocks.writeText.mockImplementation(() => clipboard.promise);
    const backend = {
      solveJson: vi.fn().mockResolvedValue(
        JSON.stringify(makeResult(1_000, 3_700)),
      ),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    const view = render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("1000", { selector: ".cost-int" });
    const timerSpy = vi.spyOn(window, "setTimeout");
    timerSpy.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    view.unmount();
    await act(async () => {
      clipboard.resolve();
      await clipboard.promise;
    });

    expect(timerSpy).not.toHaveBeenCalled();
    timerSpy.mockRestore();
  });

  it("按整铲配: 请求带一铲吨数, 配方行与导出清单都写铲数", async () => {
    const result = makeResult(1_000, 3_700);
    result.orders = [{ ...result.orders[0], shovels: 1_233 }];
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    const onNavigate = vi.fn();

    render(<TodayScreen onNavigate={onNavigate} />);
    await screen.findByText("今日配方");

    const request = JSON.parse(backend.solveJson.mock.calls[0][0] as string);
    expect(request.shovel_tons).toBe(3);
    expect(screen.getByText(/3700 吨 · 1233 铲/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /一铲 3 吨/ }));
    expect(onNavigate).toHaveBeenCalledWith("me");

    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));
    expect(mocks.writeText.mock.calls[0][0]).toContain("3700吨 1233铲");
  });

  it("在「我的」改了一铲吨数, 今日页自动重算", async () => {
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    await waitFor(() => expect(backend.solveJson).toHaveBeenCalledTimes(1));

    emit("shovel_changed");
    await waitFor(() => expect(backend.solveJson).toHaveBeenCalledTimes(2));
  });

  it("导出订单文本用实际成本结算, 不是报价 (符号: 修 defect#9 只改了 CostCard 没改导出)", async () => {
    const result = makeResult(1_000, 3_700);
    result.cost = {
      ...result.cost!,
      penalty_per_ton: 20,
      net_per_ton: 1_020,
      total_net: 1_020 * 3_700,
    };
    result.orders = [
      {
        coal: "测试煤",
        ratio: 1,
        tons: 3_700,
        cif_amount: 1_000 * 3_700,
        cif_eff_per_ton: 1_020,
        cif_eff_amount: 1_020 * 3_700,
      },
    ];
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));

    const text = mocks.writeText.mock.calls[0][0] as string;
    expect(text).toContain("调整后估算成本 1020.00 元/吨");
    expect(text).toContain(`¥${(1_020 * 3_700).toLocaleString("zh-CN")}`);
    expect(text).not.toContain(`¥${(1_000 * 3_700).toLocaleString("zh-CN")}`);
  });

  it("买入修正与卖出扣款刚好互相抵消时, 导出文本仍展示实际成本明细而不是糊弄成单纯到厂价", async () => {
    // net_per_ton === cif_per_ton (两笔调整数值抵消), 但两笔调整确实各自发生过.
    // 用共享判定 hasCostAdjustments (而不是 |net-cif|>eps) 才能识别出这种情况.
    const result = makeResult(1_000, 3_700);
    result.cost = {
      ...result.cost!,
      purchase_adjust_per_ton: -30,
      penalty_per_ton: 30,
      net_per_ton: 1_000,
    };
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));

    const text = mocks.writeText.mock.calls[0][0] as string;
    expect(text).toContain("调整后估算成本 1000.00 元/吨 (出厂估价 1000.00，不含运费)");
  });

  it("状态卡的总额徽章也用净总成本, 不是报价合计", async () => {
    const result = makeResult(1_000, 3_700);
    result.cost = {
      ...result.cost!,
      penalty_per_ton: 20,
      net_per_ton: 1_020,
      total_net: 1_020 * 3_700,
    };
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    const netTotal = (1_020 * 3_700).toLocaleString("zh-CN");
    const quotedTotal = (1_000 * 3_700).toLocaleString("zh-CN");
    expect(screen.getByText(`总额 ${netTotal} 元`)).toBeTruthy();
    expect(screen.queryByText(`总额 ${quotedTotal} 元`)).toBeNull();
  });
});

describe("TodayScreen 只按估算价", () => {
  it("不再提示报价时效, 也不按现货指数推算旧报价", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("1000", { selector: ".cost-int" });

    expect(screen.queryByText(/报价停留在/)).toBeNull();
    expect(screen.queryByText(/随焦煤现货指数/)).toBeNull();
    // 参与求解的煤数 = 启用的煤 (全部按估算价), 不再是"有报价的煤"
    expect(screen.getByText(/参与求解 1 种煤/)).toBeTruthy();
  });
});

describe("TodayScreen 指标体检行", () => {
  it("按判定值统计合同数值界内项，计价超界和缺测均不计入页面和导出", async () => {
    const result = makeResult(1_000, 3_700);
    result.indicator_check = [
      { indicator: "petro", label_zh: "岩相", value: 0.2, judged_value: 0.2, max: 0.1,
        slack: -0.1, binding: false, status: "Unverified", method: "ReflectanceDistribution", penalty_per_ton: 10 },
      { indicator: "S", label_zh: "硫", value: 1.09, judged_value: 1.0, max: 1.0,
        binding: false, status: "TolerancePass" },
      { indicator: "Y", label_zh: "胶质", value: 0.0, judged_value: null, min: 10,
        binding: false, status: "Unverified", method: "Unavailable" },
    ];
    mocks.getBackend.mockResolvedValue({ solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)) });
    render(<TodayScreen onNavigate={vi.fn()} />);
    expect(await screen.findByText("1/3 项数值界内")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));
    expect(mocks.writeText.mock.calls[0][0]).toContain("数值界内 1/3");
  });

  it("计价指标显示扣款额而不是通过/未通过徽章", async () => {
    const result = makeResult(1_000, 3_700);
    result.indicator_check = [
      {
        indicator: "S",
        label_zh: "硫",
        value: 0.6,
        max: 0.5,
        binding: true,
        status: "Fail",
        penalty_per_ton: 12.5,
      },
    ];
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.getByText("扣 12.50 元/吨")).toBeTruthy();
    expect(screen.queryByText("未通过")).toBeNull();
  });

  it("非计价指标 (penalty_per_ton 为 null) 仍显示既有的通过/未通过徽章", async () => {
    const result = makeResult(1_000, 3_700);
    result.indicator_check = [
      {
        indicator: "S",
        label_zh: "硫",
        value: 0.6,
        max: 0.5,
        binding: true,
        status: "Fail",
        penalty_per_ton: null,
      },
    ];
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.getByText("未通过")).toBeTruthy();
    expect(screen.queryByText(/^扣 /)).toBeNull();
  });
});

describe("TodayScreen 捣固公式 CSR 估算", () => {
  const csrCheck = {
    indicator: "CSR",
    label_zh: "焦炭强度",
    value: 62.82,
    min: 62,
    binding: false,
    status: "Unverified" as const,
  };

  it("有估算值时在焦炭强度格里并列显示, 主显示仍是线性结果", async () => {
    const result = makeResult(1_000, 3_700);
    result.indicator_check = [csrCheck];
    result.csr_stamp_estimate = 68.573;
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.getByText(/^捣固公式估算 68\.6 · 仅供参考, 不参与达标判定/)).toBeTruthy();
  });

  it("没有估算值时不显示这一行", async () => {
    const result = makeResult(1_000, 3_700);
    result.indicator_check = [csrCheck];
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.queryByText(/捣固公式估算/)).toBeNull();
  });
});

describe("TodayScreen 采购扣款模板缺失告警 (Step 8)", () => {
  it("启用煤有采购保证值但本机没有扣款模板时, 端到端显示告警", async () => {
    // localStorage 里没有 doudou_blend.penalty_template.v1 (beforeEach 已清空),
    // 模拟"模板没同步到这台设备"; 该煤的保证值走 coal_prefs mock 注入.
    mocks.coalPrefs.value = {
      测试煤: { purchase_guarantees: { S: 0.5 } },
    };
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    const warning = screen.getByRole("alert");
    expect(warning.textContent).toContain("没算进成本");
    expect(warning.textContent).toContain("测试煤");
  });

  it("没有采购保证值时不显示告警", async () => {
    mocks.coalPrefs.value = {};
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("TodayScreen 采购条款单次扫描 (BLOCKING 1+2: 一次算, 两处用)", () => {
  type SentCoal = {
    name: string;
    purchase_terms?: {
      clauses: Array<{ indicator: string; guarantee: number }>;
    };
  };

  it("匹配到模板的煤, 求解请求里的 purchase_terms 带着正确条款 (LP 靠它算出非零买入修正)", async () => {
    mocks.coalPrefs.value = {
      测试煤: { purchase_guarantees: { S: 0.5 } },
    };
    setPenaltyTemplate({
      clauses: [
        {
          indicator: "S",
          direction: "Upper",
          penalty: { tiers: [{ rate: 80 }], reject: 1.5 },
        },
      ],
    });
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    const request = JSON.parse(
      backend.solveJson.mock.calls[0][0] as string,
    ) as { price_factor: { extra_coals: SentCoal[] } };
    const coal = request.price_factor.extra_coals.find((c) => c.name === "测试煤");

    // 这里只能验证"字段正确送到了请求里" —— purchase_adjust_per_ton 是不是
    // 真的非零是 Rust 求解器(blend_kit)算出来的, 不在前端测试覆盖范围内.
    expect(coal?.purchase_terms?.clauses).toEqual([
      { indicator: "S", direction: "Upper", guarantee: 0.5, penalty: expect.anything() },
    ]);
  });

  it("孤儿保证值的煤, 求解请求里没有它的 purchase_terms —— 告警说的\"没算进成本\"是真的", async () => {
    mocks.coalPrefs.value = {
      测试煤: { purchase_guarantees: { S: 0.5 } },
    };
    // 不设置本机模板 → 孤儿.
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    const request = JSON.parse(
      backend.solveJson.mock.calls[0][0] as string,
    ) as { price_factor: { extra_coals: SentCoal[] } };
    const coal = request.price_factor.extra_coals.find((c) => c.name === "测试煤");

    expect(coal?.purchase_terms).toBeUndefined();
  });
});

describe("TodayScreen 不可行", () => {
  function makeInfeasible(
    bounds: BlendResult["infeasible_bounds"],
  ): BlendResult {
    return {
      ok: false,
      reason: "约束冲突, LP 不可行",
      infeasible_bounds: bounds,
      recipe: {},
      cost: null,
      orders: [],
      indicator_check: [],
      warnings: ["剔除 高硫煤: 缺指标 胶质"],
      quality_status: "NeedsReview",
    };
  }

  /**
   * 回归: 不可行时整屏提前 return, 只剩一句"约束冲突"和一个重试按钮 ——
   * 煤池、合同、吨数这些排查不可行唯一的抓手全被藏了起来.
   */
  it("不可行时保留输入摘要, 并逐项指出哪条约束够不到", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(
        JSON.stringify(
          makeInfeasible([
            {
              indicator: "A",
              label_zh: "灰",
              direction: "Upper",
              required: 10,
              enforced: 10,
              margin: 0,
              achievable: 11.3125,
              relax_to: 11.4,
            },
          ]),
        ),
      ),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 不可行");

    // 输入摘要: 合同、参与求解的煤数、采购吨数都还在屏上
    expect(
      (screen.getByLabelText("采购总吨数") as HTMLInputElement).value,
    ).toBe("3700");
    expect(screen.getByRole("button", { name: /默认测试合同/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /参与求解 1 种煤/ })).toBeTruthy();

    // 诊断表: 指名真凶并给出数字
    expect(screen.getByText("灰")).toBeTruthy();
    expect(screen.getByText("≤10.00")).toBeTruthy();
    expect(screen.getByText("11.31")).toBeTruthy();
    expect(screen.getByText("≤11.40")).toBeTruthy();

    // 求解侧的警告照常提示
    expect(screen.getByText("剔除 高硫煤: 缺指标 胶质")).toBeTruthy();

    // 吨数是同步的, 只是没算出配方 —— 不能因为"不可行也算不可操作"就倒打一耙
    expect(screen.queryByText(/采购量尚未与当前结果同步/)).toBeNull();

    // 没有配方就没有可导出、可保存的东西, 但重试必须在
    expect(screen.getByRole("button", { name: "重试" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "导出订单" })).toBeNull();
    expect(screen.queryByRole("button", { name: "保存方案" })).toBeNull();
  });

  // ok=true 却没有成本结构: 这不是合同不可行, "去合同放宽某项约束"是错的指路.
  it("结果不完整时不给放宽合同的建议", async () => {
    const incomplete = makeInfeasible([]);
    incomplete.ok = true;
    incomplete.reason = null;
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(incomplete)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 结果不完整");

    expect(screen.queryByText(/建议: 去「合同」放宽某项约束/)).toBeNull();
    expect(
      (screen.getByLabelText("采购总吨数") as HTMLInputElement).value,
    ).toBe("3700");
  });

  it("定位不到单项约束时如实说明, 不退回一句笼统的约束冲突", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi
        .fn()
        .mockResolvedValue(JSON.stringify(makeInfeasible([]))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 不可行");

    expect(
      screen.getByText(/没有单独一项约束能解释这次不可行/),
    ).toBeTruthy();
    expect(
      (screen.getByLabelText("采购总吨数") as HTMLInputElement).value,
    ).toBe("3700");
  });

  it("核心原文里的 LP 术语只在显示时换成人话", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeInfeasible([]))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 不可行");

    expect(screen.getByText("合同要求互相冲突, 现有的煤怎么配都达不到")).toBeTruthy();
    expect(screen.queryByText(/LP/)).toBeNull();
  });

  it("合同缺上限/下限时不给放宽建议、不给重试, 只指向合同页", async () => {
    // 合同完不完整由今日页直接校验发给核心的 specs, 不靠核心报错文案 ——
    // 这里核心的 reason 故意写成不相干的话, 指引也必须一样.
    mocks.userContract.value = [
      { indicator: "A", direction: "Upper", min: null, max: null, enabled: true },
    ];
    const infeasible = makeInfeasible([]);
    infeasible.reason = "约束冲突, LP 不可行";
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(infeasible)),
      saveHistory: vi.fn(),
    });
    const onNavigate = vi.fn();

    render(<TodayScreen onNavigate={onNavigate} />);
    await screen.findByText("✗ 不可行");

    expect(screen.queryByText(/放宽某项约束/)).toBeNull();
    expect(screen.queryByText(/启用更多煤源/)).toBeNull();
    expect(screen.queryByRole("button", { name: "重试" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "去「合同」补全" }));
    expect(onNavigate).toHaveBeenCalledWith("contract");
  });

  // 求解器没算出结论 ≠ 合同不可行: 合同也许本来配得出, 劝人放宽合同是错的指路.
  it("没算出结论时不给放宽合同的建议, 仍可重试", async () => {
    const undetermined = makeInfeasible([]);
    undetermined.reason = "求解器没有算出可靠结论 (迭代停滞), 无法判定合同是否可行";
    undetermined.undetermined = true;
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(undetermined)),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 这次没算出结论");

    expect(screen.queryByText(/放宽某项约束/)).toBeNull();
    expect(screen.queryByText(/启用更多煤源/)).toBeNull();
    expect(screen.getByRole("button", { name: "重试" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "去「合同」补全" })).toBeNull();
  });

  it("合同完整时的不可行仍有重试", async () => {
    mocks.userContract.value = [
      { indicator: "A", direction: "Upper", min: null, max: 10, enabled: true },
    ];
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeInfeasible([]))),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("✗ 不可行");

    expect(screen.getByRole("button", { name: "重试" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "去「合同」补全" })).toBeNull();
  });
});

describe("TodayScreen 采购吨数输入", () => {
  it("全角数字与千分位照常认, 输入框是文本框 + 数字键盘", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    });
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    const input = screen.getByLabelText("采购总吨数") as HTMLInputElement;
    expect(input.type).toBe("text");
    fireEvent.change(input, { target: { value: "３,８００" } });
    fireEvent.blur(input);
    expect(mocks.setQuantity).toHaveBeenCalledWith(3_800);
    expect(input.value).toBe("3800");
  });
});

describe("TodayScreen 结果提示", () => {
  function mockSolve(result: BlendResult) {
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    return backend;
  }

  it("带了一铲吨数却没凑成整铲: 配方卡与导出清单都提示", async () => {
    mockSolve(makeResult(1_000, 3_700));

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.getByText(/这次没凑成整铲 \(一铲 3 吨\)/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "导出订单" }));
    await waitFor(() => expect(mocks.writeText).toHaveBeenCalledTimes(1));
    expect(mocks.writeText.mock.calls[0][0]).toContain("这次没凑成整铲 (一铲 3 吨)");
  });

  it("凑成整铲时不提示", async () => {
    const result = makeResult(1_000, 3_700);
    result.orders = [{ ...result.orders[0], shovels: 1_233 }];
    mockSolve(result);

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.queryByText(/没凑成整铲/)).toBeNull();
  });

  it("基准报价没取到、退回内置基准时, 成本卡提示估价可能不是最新的", async () => {
    mocks.fetchBenchmarks.mockRejectedValue(new Error("服务异常"));
    mockSolve(makeResult(1_000, 3_700));

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.getByText(/基准报价没取到/)).toBeTruthy();
  });

  it("基准报价正常取到时不提示", async () => {
    mockSolve(makeResult(1_000, 3_700));

    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    expect(screen.queryByText(/基准报价没取到/)).toBeNull();
  });

  it("求解失败只显示原因, 不带 Error: 前缀", async () => {
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockRejectedValue(new Error("服务暂时不可用")),
      saveHistory: vi.fn(),
    });

    render(<TodayScreen onNavigate={vi.fn()} />);

    expect(await screen.findByText("服务暂时不可用")).toBeTruthy();
    expect(screen.queryByText(/Error:/)).toBeNull();
  });
});

describe("TodayScreen 煤价对比 (价格因子)", () => {
  const priceFactor = {
    description: "出处说明",
    adjusts: [
      {
        indicator: "S",
        direction: "Upper" as const,
        base: 1.3,
        premium_rate: 150,
        discount_rate: 250,
      },
    ],
  };
  const coalValues = [
    {
      name: "测试煤",
      fob: 900,
      adjustment: 120,
      points: 1120,
      fair: 860,
      gap: 40,
      ratio: 900 / 860,
      parts: [{ indicator: "S", amount: 120 }],
      missing: [],
      extrapolated: [],
    },
  ];

  it("master 没有估价参数时不求解, 说明原因", async () => {
    mocks.loadMaster.mockResolvedValue({ ...master, price_factor: null });
    const backend = { solveJson: vi.fn(), saveHistory: vi.fn() };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    expect(await screen.findByText(/缺少估价参数/)).toBeTruthy();
    expect(backend.solveJson).not.toHaveBeenCalled();
  });

  it("所有煤只进 price_factor.extra_coals 按估算价求解; master 与旧偏好里的价格都不带", async () => {
    mocks.coalPrefs.value = {
      测试煤: { enabled: true, fob_override: 1_200, frt_override: 24 } as CoalPrefs[string],
    };
    mocks.loadMaster.mockResolvedValue({
      ...master,
      coals: [
        ...master.coals,
        { name: "带价煤", status: "verified", props: { S: 0.8 }, fob: 1_500, frt: 50 },
      ],
      price_factor: priceFactor,
    });
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    const sent = JSON.parse(backend.solveJson.mock.calls[0][0] as string);
    expect(sent.coals).toEqual([]);
    expect(sent.price_factor.extra_coals).toEqual([
      { name: "测试煤", props: { S: 0.5 }, fob: 0, frt: 0 },
      { name: "带价煤", props: { S: 0.8 }, fob: 0, frt: 0 },
    ]);
    // 说明文字与服务端配置 (指数序列) 不进求解请求, 与服务端去掉的字段一致.
    expect("description" in sent.price_factor).toBe(false);
    expect("index_series" in sent.price_factor).toBe(false);
    expect(sent.price_factor.adjusts).toEqual(priceFactor.adjusts);
  });

  it("全池无报价也求解: 打开 estimate_unpriced; 没有基准报价时不另找市场价", async () => {
    // active 煤默认不启用; 线上用户是在煤池里逐个启用的.
    mocks.coalPrefs.value = { 无价煤: { enabled: true } };
    mocks.loadMaster.mockResolvedValue({
      ...master,
      coals: [
        { name: "无价煤", status: "active", props: { S: 0.8 }, fob: null, frt: 50 },
      ],
      price_factor: priceFactor,
    });
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    const sent = JSON.parse(backend.solveJson.mock.calls[0][0] as string);
    expect(sent.coals).toEqual([]);
    expect(sent.price_factor.estimate_unpriced).toBe(true);
    expect("market_price" in sent.price_factor).toBe(false);
    expect("benchmarks" in sent.price_factor).toBe(false);
    expect(sent.price_factor.extra_coals.map((c: { name: string }) => c.name)).toEqual([
      "无价煤",
    ]);
  });

  it("有基准报价时按基准估价, 不带市场价", async () => {
    mocks.fetchBenchmarks.mockResolvedValue([
      {
        name: "晋中中硫主焦",
        coal_type: "焦煤",
        props: { S: 1.3, A: 10.5 },
        price: 2050,
        date: "2026-10-10",
        current_price: 2010,
        origin: "stored",
        id: "x",
        index_ratio: 0.98,
        index_date: "2026-10-15",
      },
    ]);
    mocks.coalPrefs.value = { 无价煤: { enabled: true } };
    mocks.loadMaster.mockResolvedValue({
      ...master,
      coals: [
        { name: "无价煤", status: "active", coal_type: "瘦煤", props: { S: 0.8 }, fob: null, frt: 50 },
      ],
      price_factor: priceFactor,
    });
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(makeResult(1_000, 3_700))),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    const sent = JSON.parse(backend.solveJson.mock.calls[0][0] as string);
    // 只带核心认识的字段; 出处层与指数推算信息留在界面.
    expect(sent.price_factor.benchmarks).toEqual([
      {
        name: "晋中中硫主焦",
        coal_type: "焦煤",
        props: { S: 1.3, A: 10.5 },
        price: 2050,
        date: "2026-10-10",
        current_price: 2010,
      },
    ]);
    expect("market_price" in sent.price_factor).toBe(false);
    expect(sent.price_factor.extra_coals[0].coal_type).toBe("瘦煤");
  });

  it("一种煤都没启用时, 提示无可求解的煤", async () => {
    mocks.loadMaster.mockResolvedValue({
      ...master,
      coals: [
        { name: "无价煤", status: "active", props: { S: 0.8 }, fob: null, frt: null },
      ],
    });
    const backend = { solveJson: vi.fn(), saveHistory: vi.fn() };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    expect(await screen.findByText(/没有可参与求解的煤/)).toBeTruthy();
    expect(backend.solveJson).not.toHaveBeenCalled();
  });

  it("今日页只放配方: 不列单矿煤价对比 (拿不到真实矿价), 也不重复放指数卡 (行情条已有)", async () => {
    mocks.fetchMcci.mockResolvedValue([
      {
        code: "LJM_FM",
        type_name: "肥煤",
        name: "肥煤指数",
        coal_type: "肥煤",
        props: { S: 1.8 },
        points: [
          { date: "2026-10-23", price: 2188.7 },
          { date: "2026-10-26", price: 2200 },
        ],
      },
    ]);
    const result = makeResult(1_000, 3_700);
    result.coal_values = coalValues;
    result.market_price = 768;
    mocks.getBackend.mockResolvedValue({
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    });
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");
    expect(screen.queryByText("煤价对比 (按质量)")).toBeNull();
    expect(screen.queryByText("炼焦煤价格指数")).toBeNull();
  });
});

describe("TodayScreen 精简", () => {
  it("不再请求价格稳健性, 也不显示估价可靠度卡; 解出来时不显示求解提示框", async () => {
    const result = makeResult(1_000, 3_700);
    result.warnings = ["剔除 兴家沟: 缺指标 胶质", "107 种煤无报价, 按分煤种基准估价求解"];
    result.price_robustness = {
      price_error: 124,
      swings: [],
      ask_first: [],
    } as unknown as BlendResult["price_robustness"];
    const backend = {
      solveJson: vi.fn().mockResolvedValue(JSON.stringify(result)),
      saveHistory: vi.fn(),
    };
    mocks.getBackend.mockResolvedValue(backend);
    render(<TodayScreen onNavigate={vi.fn()} />);
    await screen.findByText("今日配方");

    const request = JSON.parse(backend.solveJson.mock.calls[0][0] as string);
    expect(request).not.toHaveProperty("price_robustness");
    expect(screen.queryByText("估价可靠度")).toBeNull();
    expect(screen.queryByText("提示")).toBeNull();
    expect(screen.queryByText(/剔除 兴家沟/)).toBeNull();
  });
});
