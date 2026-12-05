# 豆哥配煤 JSON API 契约

最后更新：2026-12-04。`blend_kit::solve_json` 是命令行与 HTTP 服务端共用的
JSON 字符串边界；字段使用 Rust `serde` 默认的 `snake_case`。

## 请求：`BlendRequest`

```json
{
  "coals": [{
    "name": "临北",
    "props": {"S": 2.0, "A": 6.0, "V": 22.0, "G": 93.0,
              "Y": 17.0, "petro": 0.08, "CSR": 70.0, "M": 11.0},
    "fob": 1425.0,
    "frt": 25.0
  }],
  "specs": [{
    "indicator": "S",
    "direction": "Upper",
    "max": 2.5,
    "acceptance": {"mode": "Truncate", "decimals": 1, "tolerance": 0.0},
    "enforcement": "Hard",
    "margin": 0.02
  }],
  "total_quantity": 3700.0,
  "truncate_decimal": true
}
```

必填字段是 `coals`、`specs`、煤名、`props`、`fob` 和 `frt`。煤名必须唯一，
数量须为正数，价格及指标须为非负有限数。不认识的字段一律忽略 —— 包括旧请求里的
煤岩明细 `petrography`。选中批次的反射率保存在 `props.rran`（随机反射率均值）、
`props.petro_sd`（对应标准差）、`props.rmax`（最大反射率，仅记录），均沿用报告百分数刻度。
旧商品规格 `props.petro` 可用于单煤计价。

### 合同判定

- `direction`：`Upper`、`Lower` 或 `Range`。
- `acceptance.mode`：`Raw`、`Truncate` 或 `Round`；`decimals` 为 0–6。
- `tolerance` 是合同允许偏差；`margin` 是内部留的安全余量（只收紧求解），两者不可混用。
- `enforcement`：`Hard` 进入 LP，`Soft` 不阻断但影响总体状态，
  `Advisory` 只展示，`Priced` 超合同界按 `penalty` 扣款、越过拒收线 `penalty.reject`
  才不可行。拒收线与合同界按同一条判定规则判：判定值越过它才算越线。
- 未提供 `acceptance` 时，兼容 `truncate_decimal=true` 的旧一位小数截断规则；
  岩相不套用此旧规则。例如 S 上限 2.5 时，2.5999 可截断判定为 2.5，
  2.6000 不可通过。

### 混合指标与捣固强度

硫、灰、水分按配比加权，标 `Linear`。挥发分、粘结、胶质层厚度的加权估算标 `ProvisionalLinear`。
配合煤岩相用各入配批次同批实测的 Rran 与标准差计算。以归一化质量配比 w 近似测点份额，
μ = Σwᵢrᵢ，σ = √Σwᵢ[σᵢ² + (rᵢ−μ)²]。估算标为 `ReflectanceDistribution`。
任何正份额缺任一输入则该项待实测，估值、判定值及该项扣款均为 null，硬合同总况为 `NeedsReview`。
完整实测配方按方差约束求解；搜索上限内未确定最优时随配方提示，未找到可靠解时返回待判。
配方强度基于混合 V/G/Y，通过捣固公式估算，标 `StampCharging`。求解使用同一模型执行合同。
`coals[].props.CSR` 保留单煤记录，供估价和单煤采购条款使用。历史结果保留当时的计算方法。
合同按 CSR 阶梯扣款时，求解器按实际捣固估值计算扣款，成本收敛容差为每吨 0.00001 元。边际配煤价值按最优配方处的切线估算，成本复核一致时提供。主配方的硬性或计价岩相可估算时，价格稳健性在具备同批实测对的煤中比较。主配方的岩相扣款待实测时，暂不比较备选配方的成本差。

## 响应：`BlendResult`

`ok` 仅表示是否得到可下单配方；可信度看 `quality_status`：

- `Verified`：所有非 Advisory 合同项均已验证；
- `Estimated`：存在透明标记的代理值或未验证项；
- `NeedsReview`：Soft 项失败或结果需人工复核。

`indicator_check` 对每项给出：

- `value`：配合煤的计算值；
- `judged_value`：按合同截断/四舍五入后的判定值；
- `method`：`Linear`、`ProvisionalLinear`、`StampCharging`、`ReflectanceDistribution` 或 `Unavailable`（算不出）；`status` 见下；
- `proxy_value`、`evaluated_value`：与 `value` 是同一个量，为兼容保留；
- `uncertainty`、`model`：恒为 `null`，为兼容保留。

`status` 为 `Pass`、`TolerancePass`、`Unverified` 或 `Fail`。
`evaluation_iterations` 恒为 0，为兼容保留。以前存下的结果里可能还有
`petrography_check` 与 `Histogram` / `Moments` / `AffineCalibration` / `Regression`
这几种 `method`，现在不会再产出。

旧请求可省略新增判定字段，继续使用原有一位小数截断行为。
