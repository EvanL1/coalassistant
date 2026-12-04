// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AdminScreen } from "./AdminScreen";

const mocks = vi.hoisted(() => ({
  getCsrModel: vi.fn(),
  listOverrides: vi.fn(),
  addOverrides: vi.fn(),
  deleteOverride: vi.fn(),
  loadMaster: vi.fn(),
  invalidateMaster: vi.fn(),
  logout: vi.fn(),
  confirm: vi.fn(),
}));

vi.mock("../admin", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../admin")>()),
  getCsrModel: mocks.getCsrModel,
  listOverrides: mocks.listOverrides,
  addOverrides: mocks.addOverrides,
  deleteOverride: mocks.deleteOverride,
}));

vi.mock("../master_loader", () => ({
  loadMaster: mocks.loadMaster,
  invalidateMaster: mocks.invalidateMaster,
}));

vi.mock("../auth", () => ({ logout: mocks.logout }));

vi.mock("../apiKeys", () => ({
  listApiKeys: vi.fn().mockResolvedValue([]),
  createApiKey: vi.fn(),
  revokeApiKey: vi.fn(),
}));

const override = {
  coal_name: "临北",
  field: "CSR",
  value: 62,
  source: "化验单 A1",
  confidence: "high",
  updated_at: "2026-09-20T00:00:00Z",
  updated_by: "张三",
};

beforeEach(() => {
  for (const mock of Object.values(mocks)) mock.mockReset();
  mocks.getCsrModel.mockResolvedValue({
    samples: 7,
    required: 30,
    ready: false,
    r_squared: null,
  });
  mocks.listOverrides.mockResolvedValue([override]);
  mocks.addOverrides.mockResolvedValue(undefined);
  mocks.deleteOverride.mockResolvedValue(undefined);
  mocks.loadMaster.mockResolvedValue({ coals: [{ name: "临北" }, { name: "柳林" }] });
  mocks.confirm.mockReturnValue(true);
  vi.stubGlobal("confirm", mocks.confirm);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("AdminScreen CSR 回归模型", () => {
  it("显示回填进度", async () => {
    render(<AdminScreen />);
    await screen.findByText("已回填 7 / 需要 30 条");
    expect(screen.getByText("样本不足")).toBeTruthy();
  });
});

describe("AdminScreen 煤库数据维护", () => {
  it("新增后刷新列表 (master 缓存失效在 admin 写接口内部)", async () => {
    render(<AdminScreen />);
    await screen.findByRole("option", { name: "柳林" });

    fireEvent.change(screen.getByLabelText("煤种"), { target: { value: "柳林" } });
    fireEvent.change(screen.getByLabelText("指标"), { target: { value: "G" } });
    fireEvent.change(screen.getByLabelText("数值"), { target: { value: "78" } });
    fireEvent.change(screen.getByLabelText("来源"), { target: { value: " 报告 B " } });
    fireEvent.click(screen.getByRole("button", { name: "添加" }));

    await waitFor(() => expect(mocks.listOverrides).toHaveBeenCalledTimes(2));
    expect(mocks.addOverrides).toHaveBeenCalledWith([
      { coal: "柳林", field: "G", value: 78, source: "报告 B", confidence: "medium" },
    ]);
  });

  it("来源为空时前端拦下", async () => {
    render(<AdminScreen />);
    await screen.findByRole("option", { name: "柳林" });

    fireEvent.change(screen.getByLabelText("数值"), { target: { value: "78" } });
    fireEvent.click(screen.getByRole("button", { name: "添加" }));

    await screen.findByText(/来源必填/);
    expect(mocks.addOverrides).not.toHaveBeenCalled();
  });

  it("服务端拒绝时显示理由", async () => {
    mocks.addOverrides.mockRejectedValue(new Error("临北.CSR 基线已有值"));
    render(<AdminScreen />);
    await screen.findByRole("option", { name: "柳林" });

    fireEvent.change(screen.getByLabelText("数值"), { target: { value: "60" } });
    fireEvent.change(screen.getByLabelText("来源"), { target: { value: "x" } });
    fireEvent.click(screen.getByRole("button", { name: "添加" }));

    await screen.findByText("临北.CSR 基线已有值");
  });

  it("确认后删除一行覆盖值", async () => {
    render(<AdminScreen />);
    const row = (await screen.findByText("化验单 A1")).closest("tr")!;
    expect(within(row).getByText("张三")).toBeTruthy();

    fireEvent.click(within(row).getByRole("button", { name: "删除 临北 CSR" }));

    await waitFor(() => expect(mocks.deleteOverride).toHaveBeenCalledWith("临北", "CSR"));
    await waitFor(() => expect(mocks.listOverrides).toHaveBeenCalledTimes(2));
  });

  it("取消确认则不删除", async () => {
    mocks.confirm.mockReturnValue(false);
    render(<AdminScreen />);
    fireEvent.click(await screen.findByRole("button", { name: "删除 临北 CSR" }));
    expect(mocks.deleteOverride).not.toHaveBeenCalled();
  });
});

describe("AdminScreen 页面", () => {
  it("包含 API 密钥卡片与退出按钮", async () => {
    render(<AdminScreen />);
    expect(screen.getByText("豆哥配煤 · 后台")).toBeTruthy();
    await screen.findByText("API 密钥");

    fireEvent.click(screen.getByRole("button", { name: "退出登录" }));
    expect(mocks.logout).toHaveBeenCalledTimes(1);
  });
});
