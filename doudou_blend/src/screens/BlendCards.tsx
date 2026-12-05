import { INDICATOR_LABEL, INDICATOR_ORDER } from "../types";
import type { BlendResult, EvaluationMethod, EvaluationStatus, IndicatorCheck, QualityStatus } from "../types";
import {
  shovelExtraCostNotice,
  shovelRoundingMissed,
  shovelRoundingNotice,
} from "../domain/resultNotes";

const RECIPE_COLORS = ["#0a5fff", "#7c3aed", "#ec4899", "#f59e0b", "#10b981", "#06b6d4", "#ef4444", "#8b5cf6"];

export const QUALITY_STATUS_LABEL: Record<QualityStatus, string> = {
  Verified: "已验证",
  Estimated: "估算",
  NeedsReview: "需复核",
};

const EVALUATION_STATUS_LABEL: Record<EvaluationStatus, string> = {
  Pass: "通过",
  TolerancePass: "按规则达标",
  Unverified: "未验证",
  Fail: "未通过",
};

const EVALUATION_METHOD_LABEL: Record<EvaluationMethod, string> = {
  Linear: "线性加权",
  StampCharging: "捣固公式估算",
  ProvisionalLinear: "暂行线性",
  AffineCalibration: "仿射校准",
  Histogram: "直方图复验",
  Moments: "统计矩复验",
  ReflectanceDistribution: "同批 Rran 与标准差估算",
  Regression: "回归预测",
  Unavailable: "无法评估",
};

function legacyEvaluationStatus(check: IndicatorCheck): EvaluationStatus {
  return check.slack != null && check.slack < -0.01 ? "Fail" : "Pass";
}

function evaluationStatus(check: IndicatorCheck): EvaluationStatus {
  return check.status ?? legacyEvaluationStatus(check);
}

export function isIndicatorPassing(check: IndicatorCheck): boolean {
  if (check.method === "Unavailable" || evaluationStatus(check) === "Fail") return false;
  // 计价项超过合同值仍可按条款结算；摘要统计的是判定值是否在合同数值界内。
  const value = check.judged_value ?? check.evaluated_value ?? check.value;
  return Number.isFinite(value) && (check.min == null || value >= check.min)
    && (check.max == null || value <= check.max);
}

export function isContractIndicator(check: IndicatorCheck): boolean {
  return check.min != null || check.max != null;
}

function formatIndicatorValue(value: number): string {
  return value
    .toFixed(4)
    .replace(/\.?0+$/, "");
}

/**
 * 真实值与判定值只差求解残差或原值判定的放行量 (1e-7 量级): 当作同一个数.
 * 顶在下限上的解常比下限低一丝 (20.7999999968), 照实显示成 20.7999 反而像没达标.
 */
function sameValue(raw: number, judged: number): boolean {
  return Math.abs(raw - judged) <= 1e-6 * (1 + Math.abs(raw));
}

/**
 * 混合指标的真实值: 多出来的小数往判定值那一侧取, 而不是四舍五入. 合同按判定值算达标
 * (如保留 1 位小数、截断: 1.09999 记 1.0), 真实值若四舍五入成 1.1, 旁边又写着「记 1」,
 * 看着就自相矛盾. 加减的一点零头是为了抹掉二进制误差 (0.57 × 10000 = 5699.999…).
 */
function formatTrueValue(raw: number, judged: number): string {
  if (sameValue(raw, judged)) return formatIndicatorValue(judged);
  const scaled = raw * 1e4;
  const toward = raw > judged ? Math.floor(scaled + 1e-6) : Math.ceil(scaled - 1e-6);
  return formatIndicatorValue(toward / 1e4);
}

export function RecipeCard({
  result,
  coalTypes,
  title = "今日配方",
  shovelTons = null,
}: {
  result: BlendResult;
  coalTypes: Map<string, string>;
  title?: string;
  /** 本次请求的一铲吨数; 带了却没凑成整铲时在卡里说破. */
  shovelTons?: number | null;
}) {
  const sortedRecipe = [...result.orders].sort((a, b) => b.ratio - a.ratio);
  const roundingMissed =
    shovelTons != null && shovelRoundingMissed({ shovel_tons: shovelTons }, result);
  return (
    <div className="card today-recipe">
      <div
        className="card-title"
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
        }}
      >
        <span>{title}</span>
        <span style={{ fontSize: 11, color: "var(--c-text-3)" }}>
          选用 {sortedRecipe.length} 种煤
        </span>
      </div>
      <div className="recipe-bar">
        {sortedRecipe.map((o, i) => (
          <div
            key={o.coal}
            className="recipe-seg"
            style={{
              background: RECIPE_COLORS[i % RECIPE_COLORS.length],
              width: `${o.ratio * 100}%`,
            }}
            title={`${o.coal} ${(o.ratio * 100).toFixed(1)}%`}
          >
            {o.ratio > 0.1 ? `${(o.ratio * 100).toFixed(0)}%` : ""}
          </div>
        ))}
      </div>
      <div className="recipe-list">
        {sortedRecipe.map((o, i) => (
          <div key={o.coal} className="recipe-row">
            <div className="recipe-row-left">
              <span
                className="recipe-dot"
                style={{ background: RECIPE_COLORS[i % RECIPE_COLORS.length] }}
              />
              <span>{o.coal}</span>
              {coalTypes.get(o.coal) && (
                <span className="recipe-coal-type">{coalTypes.get(o.coal)}</span>
              )}
            </div>
            <div className="recipe-amount">
              {(o.ratio * 100).toFixed(2)}% ·{" "}
              {o.tons != null ? `${o.tons.toFixed(0)} 吨` : "-"}
              {o.shovels != null && ` · ${o.shovels} 铲`}
            </div>
          </div>
        ))}
      </div>
      {roundingMissed && shovelTons != null && (
        <p className="result-notice" role="status">
          {shovelRoundingNotice(shovelTons)}
        </p>
      )}
      {result.shovel_extra_cost != null && result.shovel_extra_cost >= 0.005 && (
        <p className="result-notice" role="status">
          {shovelExtraCostNotice(result.shovel_extra_cost)}
        </p>
      )}
    </div>
  );
}

export function IndicatorCard({ result }: { result: BlendResult }) {
  const qualityStatus = result.quality_status ?? "Estimated";
  return (
    <div className="card today-indicators">
      <div
        className="card-title"
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
        }}
      >
        <span>混合指标</span>
        <span style={{ fontSize: 11, color: "var(--c-text-3)" }}>
          {QUALITY_STATUS_LABEL[qualityStatus]}
          {result.evaluation_iterations != null
            ? ` · ${result.evaluation_iterations} 轮评估`
            : ""}
        </span>
      </div>
      <div className="indicator-grid">
        {INDICATOR_ORDER.map((key) => {
          const ic = result.indicator_check.find((c) => c.indicator === key);
          const label = INDICATOR_LABEL[key];
          if (!ic) {
            return (
              <div key={key} className="indicator-cell unconstrained">
                <div className="indicator-label">{label}</div>
                <div className="indicator-value" style={{ color: "var(--c-text-3)" }}>
                  —
                </div>
                <div className="indicator-meta">未约束</div>
              </div>
            );
          }
          const status = evaluationStatus(ic);
          const violated = status === "Fail";
          const unverified = status === "Unverified";
          const className = `indicator-cell ${
            violated
              ? "violated"
              : unverified
                ? "unverified"
                : ic.binding
                  ? "binding"
                  : ""
          }`;
          const rawValue = ic.evaluated_value ?? ic.value;
          const judgedValue = ic.judged_value ?? rawValue;
          const proxyValue = ic.proxy_value;
          const method = ic.method ?? "Linear";
          const unavailable = method === "Unavailable";
          const pricedOutside = ic.penalty_per_ton != null && !unavailable && !isIndicatorPassing(ic);
          let rangeStr = "—";
          if (ic.min != null && ic.max != null)
            rangeStr = `${ic.min}-${ic.max}`;
          else if (ic.min != null) rangeStr = `≥${ic.min}`;
          else if (ic.max != null) rangeStr = `≤${ic.max}`;
          return (
            <div key={key} className={className}>
              <div className="indicator-label">{label}</div>
              <div className="indicator-value-row">
                <div className="indicator-value">
                  {unavailable ? "—" : formatTrueValue(rawValue, judgedValue)}
                </div>
                {!unavailable && ic.penalty_per_ton != null && ic.penalty_per_ton > 1e-6 ? (
                  <span className="indicator-penalty">
                    扣 {ic.penalty_per_ton.toFixed(2)} 元/吨
                  </span>
                ) : (
                  <span
                    className={`evaluation-pill evaluation-${status.toLowerCase()}`}
                  >
                    {unavailable ? (key === "petro" ? "待实测" : "无法判定")
                      : pricedOutside && !violated ? "超合同界" : EVALUATION_STATUS_LABEL[status]}
                  </span>
                )}
              </div>
              {/* 大字是真实值; 合同按判定规则取舍后的值不同时, 另起一行说明按多少算. */}
              {unavailable ? (
                <div className="indicator-meta">{key === "petro" ? "参配煤缺同批 Rran 或标准差 S" : "缺少可用指标或评估输入"}</div>
              ) : (
                !sameValue(rawValue, judgedValue) &&
                formatTrueValue(rawValue, judgedValue) !== formatIndicatorValue(judgedValue) && (
                  <div className="indicator-meta">
                    按合同规则记 {formatIndicatorValue(judgedValue)}
                  </div>
                )
              )}
              <div className="indicator-meta">
                {rangeStr}
                {ic.binding && !violated ? " · ★ 顶格" : ""}
                {ic.uncertainty != null
                  ? ` · ±${formatIndicatorValue(ic.uncertainty)}`
                  : ""}
              </div>
              <div className="indicator-meta indicator-method">
                {EVALUATION_METHOD_LABEL[method]}
                {!unavailable && proxyValue != null &&
                Math.abs(proxyValue - rawValue) > 0.000001
                  ? ` · 代理 ${formatIndicatorValue(proxyValue)}`
                  : ""}
                {ic.model?.version ? ` · ${ic.model.version}` : ""}
                {ic.model?.in_domain === false ? " · 训练域外" : ""}
              </div>
              {/* 历史结果可能另存了捣固参考值，保留当时使用的判定口径。 */}
              {key === "CSR" && method !== "StampCharging" && result.csr_stamp_estimate != null && (
                <div className="indicator-meta">
                  捣固公式估算 {result.csr_stamp_estimate.toFixed(1)} · 仅供参考, 不参与达标判定
                  {ic.min != null && result.csr_stamp_estimate < ic.min
                    ? ` · 低于合同下限 ${ic.min}`
                    : ""}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
