import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  addOverrides,
  fetchQuoteComparison,
  deleteQuote,
  deleteOverride,
  getCsrModel,
  listOverrides,
} from "./admin";

const masterLoader = vi.hoisted(() => ({ invalidateMaster: vi.fn() }));
vi.mock("./master_loader", () => ({ invalidateMaster: masterLoader.invalidateMaster }));

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn());
  masterLoader.invalidateMaster.mockReset();
});

describe("询价对比", () => {
  it("解包明细与汇总, 不缓存", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true, quotes: [], by_type: [] }));
    await expect(fetchQuoteComparison()).resolves.toEqual({ quotes: [], by_type: [] });
    expect(fetch).toHaveBeenCalledWith("/api/admin/quotes", { credentials: "same-origin", cache: "no-store" });
  });

  it.each([null, {}, { ok: true, quotes: {}, by_type: [] }, { ok: true, quotes: [], by_type: [null] }])("拒绝损坏的响应: %j", async (body) => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse(body));
    await expect(fetchQuoteComparison()).rejects.toThrow();
  });

  it("删除询价编码 id, 服务端失败抛出原因", async () => {
    vi.mocked(fetch).mockResolvedValueOnce(jsonResponse({ ok: true }))
      .mockResolvedValueOnce(jsonResponse({ ok: false, reason: "询价不存在" }, 404));
    await deleteQuote("a/b");
    expect(fetch).toHaveBeenCalledWith("/api/admin/quotes/a%2Fb", { credentials: "same-origin", method: "DELETE" });
    await expect(deleteQuote("missing")).rejects.toThrow("询价不存在");
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("CSR 回归模型状态", () => {
  it("读取模型样本量和拟合状态", async () => {
    const model = { samples: 4, required: 30, ready: false, r_squared: null };
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true, model }));

    await expect(getCsrModel()).resolves.toEqual(model);
    expect(fetch).toHaveBeenCalledWith("/api/admin/csr-model", {
      credentials: "same-origin",
      cache: "no-store",
    });
  });

  it("非管理员的 403 理由原样抛出", async () => {
    vi.mocked(fetch).mockResolvedValue(
      jsonResponse({ ok: false, reason: "需要管理员权限" }, 403),
    );
    await expect(getCsrModel()).rejects.toThrow("需要管理员权限");
  });
});

describe("煤库覆盖层", () => {
  it("列表缺 overrides 字段时返回空数组", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true }));
    await expect(listOverrides()).resolves.toEqual([]);
    expect(fetch).toHaveBeenCalledWith("/api/master/overrides", {
      credentials: "same-origin",
      cache: "no-store",
    });
  });

  it("新增按 updates 批量格式提交", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true, applied: 1 }));
    const update = {
      coal: "临北",
      field: "CSR" as const,
      value: 62,
      source: "化验单 A1",
      confidence: "high" as const,
    };

    await addOverrides([update]);
    expect(fetch).toHaveBeenCalledWith("/api/master/coals", {
      credentials: "same-origin",
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ updates: [update] }),
    });
  });

  it("422 校验失败把 errors 列表拼成理由", async () => {
    vi.mocked(fetch).mockResolvedValue(
      jsonResponse({ ok: false, errors: ["临北.CSR 基线已有值", "来源不能为空"] }, 422),
    );

    await expect(
      addOverrides([
        { coal: "临北", field: "CSR", value: 1, source: "", confidence: "low" },
      ]),
    ).rejects.toThrow("临北.CSR 基线已有值; 来源不能为空");
  });

  it("删除对煤种和指标都做 URL 编码", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true }));

    await deleteOverride("山西/焦 煤", "CSR");
    expect(fetch).toHaveBeenCalledWith(
      "/api/master/coals/%E5%B1%B1%E8%A5%BF%2F%E7%84%A6%20%E7%85%A4/CSR",
      { credentials: "same-origin", method: "DELETE" },
    );
  });
});

describe("master 缓存失效", () => {
  it("新增覆盖值成功后失效", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true, applied: 1 }));
    await addOverrides([
      { coal: "临北", field: "CSR", value: 62, source: "化验单 A1", confidence: "high" },
    ]);
    expect(masterLoader.invalidateMaster).toHaveBeenCalledTimes(1);
  });

  it("写失败也失效 (请求可能已到服务端)", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: false, reason: "冲突" }, 500));
    await expect(deleteOverride("临北", "CSR")).rejects.toThrow("冲突");
    expect(masterLoader.invalidateMaster).toHaveBeenCalledTimes(1);
  });

  it("读接口不失效", async () => {
    vi.mocked(fetch).mockResolvedValue(jsonResponse({ ok: true }));
    await listOverrides();
    expect(masterLoader.invalidateMaster).not.toHaveBeenCalled();
  });
});
