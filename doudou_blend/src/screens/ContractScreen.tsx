/**
 * 屏 3 - 合同约束
 * 8 项 spec 的 min/max 可编辑. 存本机缓存并同步云端 (storage.ts / cloudStorage.ts).
 * "重置为默认" 恢复 master 自带的默认合同.
 * 合同在别处变了 (同步横幅选了「用云端」等): 表单没动过就重载, 动过只提示.
 */
import { useEffect, useRef, useState } from "react";
import { useAppEvents } from "../events";
import { loadMaster } from "../master_loader";
import {
  getUserContract,
  setUserContract,
  clearUserContract,
} from "../storage";
import { INDICATOR_LABEL } from "../types";
import type {
  AcceptanceMode,
  CoalMaster,
  Enforcement,
  Penalty,
  Spec,
} from "../types";
import {
  emptyPenaltyDraft,
  indicatorUnit,
  offSpecWord,
  penaltyFromDraft,
  penaltyToDraft,
  type PenaltyDraft,
  type PenaltyDraftResult,
} from "../penalty";
import { PenaltyEditor } from "../PenaltyEditor";
import {
  isPartialNumberInput,
  numberInputError,
  numberOrNull,
  parseNumberInput,
} from "../domain/numberInput";
import { errorMessage } from "../http";

const ACCEPTANCE_OPTIONS: ReadonlyArray<{
  value: AcceptanceMode;
  label: string;
}> = [
  { value: "Raw", label: "按原值" },
  { value: "Truncate", label: "截断判定" },
  { value: "Round", label: "四舍五入" },
];

const ENFORCEMENT_OPTIONS: ReadonlyArray<{
  value: Enforcement;
  label: string;
}> = [
  { value: "Hard", label: "硬约束" },
  { value: "Soft", label: "软约束" },
  { value: "Advisory", label: "仅提示" },
];

/**
 * 计价不在约束级别下拉里选, 只由计价开关控制 —— 两个入口写同一个字段, 改了
 * 一个忘了另一个就会分叉。下拉在计价打开时禁用, 这一项只为把它显示出来。
 */
const PRICED_OPTION = { value: "Priced" as Enforcement, label: "计价" };

interface FormSpec {
  indicator: string;
  direction: "Upper" | "Lower" | "Range";
  min: string;
  max: string;
  enabled: boolean;
  margin: string;
  acceptanceMode: AcceptanceMode;
  decimals: string;
  tolerance: string;
  enforcement: Enforcement;
  /**
   * 关掉计价时回到哪个约束级别。直接写死回 "Hard" 会把软约束/仅提示的指标
   * 悄悄收紧成硬约束, 用户看不出来, 却可能让方案从可行变不可行。
   */
  enforcementFallback: Enforcement;
  /**
   * 档位录入原文。真源是它, `Spec.penalty` 在保存时由它换算得出 ——
   * 两边各存一份就会出现"界面显示每 0.1% 扣 8 元、存下去却是另一个数"。
   * 关掉计价后仍然留着, 用户再打开不用重填。
   */
  penaltyDraft: PenaltyDraft;
}

function specToForm(s: Spec): FormSpec {
  const legacyAcceptance: AcceptanceMode =
    s.indicator === "petro" ? "Raw" : "Truncate";
  return {
    indicator: s.indicator,
    direction: s.direction,
    min: s.min != null ? String(s.min) : "",
    max: s.max != null ? String(s.max) : "",
    enabled: s.enabled !== false,
    margin: s.margin != null ? String(s.margin) : "",
    acceptanceMode: s.acceptance?.mode ?? legacyAcceptance,
    decimals:
      s.acceptance?.decimals != null
        ? String(s.acceptance.decimals)
        : legacyAcceptance === "Raw"
          ? ""
          : "1",
    tolerance:
      s.acceptance?.tolerance != null ? String(s.acceptance.tolerance) : "",
    enforcement: s.enforcement ?? "Hard",
    enforcementFallback: s.enforcement === "Priced" ? "Hard" : s.enforcement ?? "Hard",
    penaltyDraft: s.penalty ? penaltyToDraft(s.penalty) : emptyPenaltyDraft(),
  };
}

function optionalNumber(value: string): number | null {
  return numberOrNull(value, "indicator");
}

type NumberField = "min" | "max" | "margin" | "decimals" | "tolerance";

const FIELD_LABEL: Record<NumberField, string> = {
  min: "下限",
  max: "上限",
  margin: "安全余量",
  decimals: "判定小数位",
  tolerance: "额外容差",
};

/**
 * 每个数字框的错误; 与核心 quality.rs 的合同校验对应 (缺上下限、下限大于上限),
 * 在前端先拦住, 免得存下去今日页才报"缺少上限". 停用的项核心不看, 这里也不拦.
 */
function specFieldErrors(f: FormSpec): Record<NumberField, string | null> {
  const errors: Record<NumberField, string | null> = {
    min: null,
    max: null,
    margin: null,
    decimals: null,
    tolerance: null,
  };
  if (!f.enabled) return errors;
  const needsMin = f.direction !== "Upper";
  const needsMax = f.direction !== "Lower";
  const min = parseNumberInput(f.min, "indicator");
  const max = parseNumberInput(f.max, "indicator");
  if (needsMin) errors.min = min.ok ? (min.value == null ? "缺少下限" : null) : min.error;
  if (needsMax) errors.max = max.ok ? (max.value == null ? "缺少上限" : null) : max.error;
  if (
    f.direction === "Range" &&
    min.ok &&
    max.ok &&
    min.value != null &&
    max.value != null &&
    min.value > max.value
  ) {
    errors.min = "下限不能大于上限";
  }
  // 安全余量只对硬约束生效, 别的方式下输入框是禁用的: 残留的错值不该拦住保存.
  errors.margin = f.enforcement === "Hard" ? numberInputError(f.margin, "indicator") : null;
  errors.decimals =
    f.acceptanceMode === "Raw" ? null : numberInputError(f.decimals, "indicator");
  errors.tolerance = numberInputError(f.tolerance, "indicator");
  return errors;
}

/**
 * 这条 spec 的计价条款: 换算结果与报错一次算出。
 *
 * 界面上的红字、保存按钮能不能按、存进 `Spec.penalty` 的数, 全都读这一个结果
 * —— 各算各的就会出现"红字在这、保存却过了"这种分叉。
 */
function specPenalty(f: FormSpec): PenaltyDraftResult {
  // 停用的项 core 根本不看 (quality.rs 的校验循环 filter(|item| item.enabled)),
  // 前端也不能因为它挡住保存: 停用后计价开关跟着 disabled, 提示里那句"先关掉
  // 那项的计价开关"就指向了一个点不动的控件, 用户没有出路.
  if (!f.enabled || f.enforcement !== "Priced") return { penalty: null, error: null };
  const isUpper = f.direction === "Upper";
  const boundLabel = isUpper ? "合同上限" : "合同下限";
  if (f.direction !== "Range") {
    const bound = optionalNumber(isUpper ? f.max : f.min);
    if (bound == null) {
      return {
        penalty: null,
        error: `先填${boundLabel}: 扣款要从这条线开始算`,
      };
    }
    return penaltyFromDraft(f.penaltyDraft, {
      indicator: f.indicator,
      direction: f.direction,
      bound,
      boundLabel,
    });
  }
  return penaltyFromDraft(f.penaltyDraft, {
    indicator: f.indicator,
    direction: f.direction,
    bound: null,
    boundLabel,
  });
}

function formToSpec(f: FormSpec, penalty: Penalty | null): Spec {
  // 上限型不看下限、下限型不看上限 (核心 quality.rs 同规则): 残留的那一端丢掉,
  // 免得界面看不到的值发进核心, 矛盾时用户不知道要改哪里.
  const min = f.direction === "Upper" ? null : optionalNumber(f.min);
  const max = f.direction === "Lower" ? null : optionalNumber(f.max);
  const margin = optionalNumber(f.margin);
  const decimals = optionalNumber(f.decimals);
  const tolerance = optionalNumber(f.tolerance);
  return {
    indicator: f.indicator,
    direction: f.direction,
    min,
    max,
    enabled: f.enabled,
    margin: margin == null ? null : Math.max(0, margin),
    acceptance: {
      mode: f.acceptanceMode,
      decimals:
        f.acceptanceMode === "Raw"
          ? null
          : Math.min(6, Math.max(0, Math.trunc(decimals ?? 1))),
      tolerance: Math.max(0, tolerance ?? 0),
    },
    enforcement: f.enforcement,
    penalty,
  };
}

export function ContractScreen() {
  const [master, setMaster] = useState<CoalMaster | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [form, setForm] = useState<FormSpec[]>([]);
  const [savedFlag, setSavedFlag] = useState(false);
  // 输到一半的中间态 (末尾逗号/小数点) 输入中不亮错; 失焦或点过保存后照实报.
  const [blurred, setBlurred] = useState<ReadonlySet<string>>(new Set());
  const [triedSave, setTriedSave] = useState(false);
  const markBlurred = (field: string) =>
    setBlurred((prev) => (prev.has(field) ? prev : new Set(prev).add(field)));

  // 表单上次与哪一份已存合同、哪一份表单内容对齐 (载入、保存、重置时记下):
  // 靠它分辨"合同在别处变了没有"和"表单动过没有".
  const synced = useRef<{ contract: string; form: string } | null>(null);
  // 表单改到一半时合同在别处 (同步横幅「用云端」、另一台设备) 变了: 不丢正在填的, 只提示.
  const [changedElsewhere, setChangedElsewhere] = useState(false);

  /** 把已存的合同 (没有就用默认合同) 摆进表单. */
  function showStored(m: CoalMaster) {
    const stored = getUserContract();
    const next = (stored ?? m.default_contract.specs).map(specToForm);
    synced.current = { contract: JSON.stringify(stored), form: JSON.stringify(next) };
    setForm(next);
    setChangedElsewhere(false);
  }

  function load() {
    setLoadError(null);
    loadMaster()
      .then((m) => {
        setMaster(m);
        showStored(m);
      })
      .catch((error: unknown) => setLoadError(errorMessage(error)));
  }

  useEffect(load, []);

  useAppEvents(["contract_changed"], () => {
    // 煤库还没加载完: 加载完成时读到的就是最新合同.
    if (!master || !synced.current) return;
    // 自己保存 / 重置的回波, 或云端整份替换时顺带发的事件: 合同没变, 表单不动.
    if (JSON.stringify(getUserContract()) === synced.current.contract) return;
    // 不重载的话表单还是旧合同, 再点保存就把别处刚放弃的那份推回去了.
    if (JSON.stringify(form) === synced.current.form) showStored(master);
    else setChangedElsewhere(true);
  });

  if (loadError) {
    return (
      <div className="empty">
        <p style={{ marginBottom: 16 }}>合同加载失败: {loadError}</p>
        <button className="btn btn-primary" onClick={load}>
          重试
        </button>
      </div>
    );
  }
  if (!master) return <div className="loading">加载中...</div>;

  function updateSpec(i: number, patch: Partial<FormSpec>) {
    setForm((prev) => {
      const next = [...prev];
      const merged = { ...next[i], ...patch };
      // 约束级别一旦落在非计价档位上, 就记成"关掉计价后回哪去"。下拉和计价
      // 开关都会写 enforcement, 派生放这一处, 不在两个 onChange 里各记一次。
      if (merged.enforcement !== "Priced") {
        merged.enforcementFallback = merged.enforcement;
      }
      next[i] = merged;
      return next;
    });
  }

  // 每条 spec 的计价条款只算这一次, 下面的红字、保存拦截、写盘都用它.
  const penalties = form.map(specPenalty);
  const penaltyErrorCount = penalties.filter((p) => p.error != null).length;
  const fieldErrors = form.map(specFieldErrors);
  const visibleFieldErrors = form.map((f, i) => {
    const shown = {} as Record<NumberField, string | null>;
    for (const field of Object.keys(FIELD_LABEL) as NumberField[]) {
      const error = fieldErrors[i][field];
      shown[field] =
        error != null &&
        (triedSave || blurred.has(`${i}:${field}`) || !isPartialNumberInput(f[field]))
          ? error
          : null;
    }
    return shown;
  });
  const invalidFields = form.flatMap((f, i) =>
    (Object.keys(FIELD_LABEL) as NumberField[])
      .filter((field) => fieldErrors[i][field] != null)
      .map((field) => `${INDICATOR_LABEL[f.indicator] || f.indicator} ${FIELD_LABEL[field]}`),
  );
  const visibleInvalidFields = form.flatMap((f, i) =>
    (Object.keys(FIELD_LABEL) as NumberField[])
      .filter((field) => visibleFieldErrors[i][field] != null)
      .map((field) => `${INDICATOR_LABEL[f.indicator] || f.indicator} ${FIELD_LABEL[field]}`),
  );
  const blocked = penaltyErrorCount > 0 || invalidFields.length > 0;

  function save() {
    if (blocked) {
      // 点保存才校验输到一半的中间态: 把所有错亮出来.
      setTriedSave(true);
      return;
    }
    const specs = form.map((f, i) => formToSpec(f, penalties[i].penalty));
    // 先记下表单已与这份合同对齐: 写入时派发的变更事件才认得出是自己写的.
    synced.current = { contract: JSON.stringify(specs), form: JSON.stringify(form) };
    setChangedElsewhere(false);
    setUserContract(specs);
    setSavedFlag(true);
    setTimeout(() => setSavedFlag(false), 2000);
  }

  function reset() {
    if (!confirm("重置合同为默认值?")) return;
    const next = master!.default_contract.specs.map(specToForm);
    synced.current = { contract: JSON.stringify(null), form: JSON.stringify(next) };
    setChangedElsewhere(false);
    clearUserContract();
    setForm(next);
  }

  const isCustom = getUserContract() != null;

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">合同约束</h1>
          <div className="page-subtitle">
            {isCustom ? "用户自定义" : master.default_contract.name}
          </div>
        </div>
      </div>

      <div className="card" style={{ padding: 0 }}>
        {form.map((f, i) => (
          <SpecRow
            key={f.indicator}
            spec={f}
            penaltyError={penalties[i].error}
            fieldErrors={visibleFieldErrors[i]}
            onChange={(patch) => updateSpec(i, patch)}
            onBlurField={(field) => markBlurred(`${i}:${field}`)}
            isLast={i === form.length - 1}
          />
        ))}
      </div>

      {visibleInvalidFields.length > 0 && (
        <div
          role="alert"
          style={{
            marginTop: 12,
            fontSize: 12,
            color: "var(--c-danger)",
            padding: "0 4px",
          }}
        >
          有 {visibleInvalidFields.length} 处没填对 (已标红): {visibleInvalidFields.join("、")}，改好才能保存
        </div>
      )}

      {penaltyErrorCount > 0 && (
        <div
          style={{
            marginTop: 12,
            fontSize: 12,
            color: "var(--c-danger)",
            padding: "0 4px",
          }}
        >
          有 {penaltyErrorCount} 项的计价条款还没填对，改好才能保存（也可以先关掉那项的计价开关）
        </div>
      )}

      {changedElsewhere && (
        <div
          role="status"
          style={{
            marginTop: 12,
            padding: "8px 10px",
            borderRadius: 8,
            background: "#fef3c7",
            color: "#92400e",
            fontSize: 12,
          }}
        >
          合同已在别处更新 (云端或另一台设备)。这里是你还没保存的改动: 现在保存会覆盖更新后的合同;
          不想覆盖就切到别的页面再回来, 会载入更新后的合同。
        </div>
      )}

      <div className="action-row">
        <button className="btn btn-secondary" onClick={reset}>
          重置默认
        </button>
        <button className="btn btn-primary" onClick={save}>
          {savedFlag ? "✓ 已保存" : "保存合同"}
        </button>
      </div>

      <div
        style={{
          fontSize: 11,
          color: "var(--c-text-3)",
          marginTop: 12,
          padding: "0 4px",
        }}
      >
        提示: 截断/四舍五入决定边界值如何判定；约束安全余量用于主动收紧求解边界。
      </div>
    </>
  );
}

function SpecRow({
  spec,
  penaltyError,
  fieldErrors,
  onChange,
  onBlurField,
  isLast,
}: {
  spec: FormSpec;
  penaltyError: string | null;
  fieldErrors: Record<NumberField, string | null>;
  onChange: (patch: Partial<FormSpec>) => void;
  onBlurField: (field: NumberField) => void;
  isLast: boolean;
}) {
  const label = spec.indicator === "CSR" ? "捣固焦炭强度 CSR" : INDICATOR_LABEL[spec.indicator] || spec.indicator;
  const isPriced = spec.enforcement === "Priced";
  // 上限型超了才扣, 下限型不达标才扣 —— 说反了用户会照着反的方向填合同.
  const offSpec = offSpecWord(spec.direction);
  // 区间型指标 core 不支持计价(上下限两头都要卡, 扣款算不出方向).
  const canPrice = spec.direction !== "Range";
  const enforcementOptions = isPriced
    ? [...ENFORCEMENT_OPTIONS, PRICED_OPTION]
    : ENFORCEMENT_OPTIONS;
  const enforcementLabel =
    enforcementOptions.find((option) => option.value === spec.enforcement)
      ?.label ?? spec.enforcement;
  const acceptanceLabel =
    ACCEPTANCE_OPTIONS.find(
      (option) => option.value === spec.acceptanceMode,
    )?.label ?? spec.acceptanceMode;

  return (
    <div
      data-testid={`spec-${spec.indicator}`}
      style={{
        padding: "12px 14px",
        borderBottom: isLast ? "none" : "1px solid var(--c-border)",
        opacity: spec.enabled ? 1 : 0.5,
      }}
    >
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          marginBottom: 8,
        }}
      >
        <div>
          <div style={{ fontSize: 15, fontWeight: 600 }}>{label}</div>
          <div style={{ fontSize: 11, color: "var(--c-text-3)" }}>
            {spec.direction === "Upper"
              ? "上限 (越低越好)"
              : spec.direction === "Lower"
              ? "下限 (越高越好)"
              : "目标范围"}
          </div>
        </div>
        <div
          className={`toggle ${spec.enabled ? "on" : ""}`}
          aria-label={`启用${label}约束`}
          onClick={() => onChange({ enabled: !spec.enabled })}
        />
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "1fr 1fr",
          gap: 8,
        }}
      >
        {(spec.direction === "Lower" || spec.direction === "Range") && (
          <NumberInput
            label="≥"
            value={spec.min}
            error={fieldErrors.min}
            disabled={!spec.enabled}
            onChange={(v) => onChange({ min: v })}
            onBlur={() => onBlurField("min")}
          />
        )}
        {spec.direction === "Upper" && (
          <NumberInput
            label="任意值 (无下限)"
            value="—"
            disabled
            onChange={() => {}}
          />
        )}
        {(spec.direction === "Upper" || spec.direction === "Range") && (
          <NumberInput
            label="≤"
            value={spec.max}
            error={fieldErrors.max}
            disabled={!spec.enabled}
            onChange={(v) => onChange({ max: v })}
            onBlur={() => onBlurField("max")}
          />
        )}
        {spec.direction === "Lower" && (
          <NumberInput
            label="任意值 (无上限)"
            value="—"
            disabled
            onChange={() => {}}
          />
        )}
      </div>

      <details style={{ marginTop: 8 }}>
        <summary
          style={{
            cursor: "pointer",
            color: "var(--c-text-3)",
            fontSize: 10,
          }}
        >
          判定设置 · {enforcementLabel} · {acceptanceLabel}
        </summary>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 1fr",
            gap: 8,
            marginTop: 8,
            paddingTop: 8,
            borderTop: "1px dashed var(--c-border)",
          }}
        >
          <SelectInput
            label="约束级别"
            value={spec.enforcement}
            disabled={!spec.enabled || isPriced}
            options={enforcementOptions}
            onChange={(v) => onChange({ enforcement: v as Enforcement })}
          />
          <SelectInput
            label="判定方式"
            value={spec.acceptanceMode}
            disabled={!spec.enabled}
            options={ACCEPTANCE_OPTIONS}
            onChange={(v) =>
              onChange({ acceptanceMode: v as AcceptanceMode })
            }
          />
          <NumberInput
            label="判定小数位"
            value={spec.acceptanceMode === "Raw" ? "—" : spec.decimals}
            error={fieldErrors.decimals}
            disabled={!spec.enabled || spec.acceptanceMode === "Raw"}
            onChange={(v) => onChange({ decimals: v })}
            onBlur={() => onBlurField("decimals")}
          />
          <NumberInput
            label="额外容差"
            value={spec.tolerance}
            error={fieldErrors.tolerance}
            disabled={!spec.enabled}
            onChange={(v) => onChange({ tolerance: v })}
            onBlur={() => onBlurField("tolerance")}
          />
          <NumberInput
            label="安全余量（仅硬约束）"
            value={spec.margin}
            error={fieldErrors.margin}
            disabled={!spec.enabled || spec.enforcement !== "Hard"}
            onChange={(v) => onChange({ margin: v })}
            onBlur={() => onBlurField("margin")}
          />
        </div>
        <div
          style={{
            marginTop: 6,
            color: "var(--c-text-3)",
            fontSize: 10,
          }}
        >
          {spec.enforcement === "Hard"
            ? "硬约束参与求解并决定方案可行性"
            : spec.enforcement === "Soft"
              ? "软约束允许输出，但会标记偏差"
              : spec.enforcement === "Priced"
                ? `计价项不判不合格，${offSpec}按合同扣款折进每吨成本`
                : "仅提示项不限制最低成本方案"}
        </div>

        <div
          style={{
            marginTop: 8,
            paddingTop: 8,
            borderTop: "1px dashed var(--c-border)",
          }}
        >
          <label
            style={{
              display: "flex",
              alignItems: "center",
              gap: 6,
              fontSize: 12,
              color: "var(--c-text-2)",
              opacity: spec.enabled && canPrice ? 1 : 0.5,
            }}
          >
            <input
              type="checkbox"
              checked={isPriced}
              disabled={!spec.enabled || !canPrice}
              onChange={(event) =>
                onChange(
                  event.target.checked
                    ? { enforcement: "Priced" }
                    : { enforcement: spec.enforcementFallback },
                )
              }
            />
            按扣款计价（{offSpec}不判不合格，按合同扣款折进成本）
          </label>
          {!canPrice && (
            <div style={{ marginTop: 4, fontSize: 10, color: "var(--c-text-3)" }}>
              区间型指标不能计价：改成只卡上限或只卡下限才能按扣款算
            </div>
          )}
          {isPriced && (
            <PenaltyEditor
              draft={spec.penaltyDraft}
              unit={indicatorUnit(spec.indicator)}
              direction={spec.direction === "Lower" ? "Lower" : "Upper"}
              error={penaltyError}
              onChange={(penaltyDraft) => onChange({ penaltyDraft })}
            />
          )}
        </div>
      </details>
    </div>
  );
}

/** 文本框 + 数字键盘: type=number 会把认不出的字悄悄变成空, 用户看不出填错了. */
function NumberInput({
  label,
  value,
  disabled,
  error,
  onChange,
  onBlur,
}: {
  label: string;
  value: string;
  disabled?: boolean;
  error?: string | null;
  onChange: (v: string) => void;
  onBlur?: () => void;
}) {
  return (
    <label
      style={{
        background: "var(--c-bg)",
        borderRadius: 8,
        padding: "8px 10px",
        display: "flex",
        flexDirection: "column",
        gap: 2,
        opacity: disabled ? 0.5 : 1,
        boxShadow: error ? "inset 0 0 0 1px var(--c-danger)" : undefined,
      }}
    >
      <span style={{ fontSize: 10, color: "var(--c-text-3)" }}>{label}</span>
      <input
        type="text"
        inputMode="decimal"
        value={value === "—" ? "" : value}
        disabled={disabled}
        aria-invalid={error ? true : undefined}
        placeholder="—"
        onChange={(e) => onChange(e.target.value)}
        onBlur={onBlur}
        style={{
          background: "transparent",
          border: "none",
          outline: "none",
          fontSize: 14,
          fontWeight: 600,
          fontVariantNumeric: "tabular-nums",
          fontFamily: "inherit",
          color: "var(--c-text)",
          padding: 0,
        }}
      />
      {error && (
        <span style={{ fontSize: 10, color: "var(--c-danger)" }}>{error}</span>
      )}
    </label>
  );
}

function SelectInput({
  label,
  value,
  disabled,
  options,
  onChange,
}: {
  label: string;
  value: string;
  disabled?: boolean;
  options: ReadonlyArray<{ value: string; label: string }>;
  onChange: (value: string) => void;
}) {
  return (
    <label
      style={{
        background: "var(--c-bg)",
        borderRadius: 8,
        padding: "8px 10px",
        display: "flex",
        flexDirection: "column",
        gap: 2,
        opacity: disabled ? 0.5 : 1,
      }}
    >
      <span style={{ fontSize: 10, color: "var(--c-text-3)" }}>{label}</span>
      <select
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
        style={{
          background: "transparent",
          border: "none",
          outline: "none",
          fontSize: 13,
          fontWeight: 600,
          fontFamily: "inherit",
          color: "var(--c-text)",
          padding: 0,
        }}
      >
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
    </label>
  );
}
