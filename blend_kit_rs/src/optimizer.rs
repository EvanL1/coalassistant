//! 配煤求解器.
//!
//! 合同与验算共用指标公式。捣固 CSR 在 M40 空间约束，岩相用各入配批次的全方差计算。

mod reflectance;
pub(crate) use reflectance::SEARCH_NOTE as REFLECTANCE_SEARCH_NOTE;
mod stamp_pricing;

use crate::model::*;
use crate::penalty::{cif_eff, cif_eff_or_quoted, clauses_missing_assay, tiered_amount};
use crate::predict::{stamp_m40_for_csr, valid_stamp_m40, STAMP_PEAK_M40};
use crate::quality::{
    accept_slack, acceptance_rule, check_value, executed_lower, executed_upper, formula_for,
    grid_ceil, grid_floor, judging_allowance, quantum, validate_request, MetricFormula,
};
use clarabel::algebra::CscMatrix;
use clarabel::solver::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const SOLUTION_TOLERANCE: f64 = 1e-8;
/// 可行性复核的相对容限. 比 SOLUTION_TOLERANCE 宽, 因为档位列不经归一化重投影,
/// 残差保持在 Clarabel 的原始收敛量级 (~1e-8..1e-7).
///
/// 判据是 `activity <= bound + 本值 * (1 + magnitude)`, 其中
/// `magnitude = Σ|aᵢxᵢ|` 再与 `|bound|` 取大. 它**对所有行生效**, 不止计价行.
///
/// 曾经写着"纯 Hard 配方残差本就在 1e-13 量级, 用不满这点容限" —— 这句是错的,
/// 只对 Σx=1 那一行成立 (配比列经归一化重投影, 残差才塌到 1e-13). 指标约束行不
/// 重投影, 残差就是 Clarabel 的原始收敛量级, Hard 行同样吃满这点容限.
///
/// 取值依据 (**已被实测表取代, 保留是为了说明那个 16 倍是怎么来的**): 92 组良态
/// 计价输入 (合同上限 10.0, 单档 rate 10, ash 10.0~13.0 × reject 11.0~15.0) 实测
/// 156 行, 最大 residual/(1+magnitude) = 6.36e-9, 号称留出约 16 倍余量.
/// 那只是一张**窄网格**: 只有计价行、只有一个煤种、界只动了 ash 一项.
///
/// ⚠ **真实余量只剩 1.03 倍** —— 宽网格实测已经贴着本值的 96.7%.
/// 具体数字见 `quality::ACCEPT_TOLERANCE` 那张实测表 (本 crate 唯一真源), 本处不
/// 复述: 抄一份就多一处会各自变旧的地方, 这事已经发生过.
///
/// 越过这条线的解由 LP 自己判不可行. 也就是说, 解后复核对齐之后,"可行合同报不可行"
/// 的风险整体**转移到了本常量上**: 残差再漂约 3% 就复发, 只是发作点从体检挪到了 LP
/// 自己. 煤池变宽、合同变紧、Clarabel 升级, 任何一样都可能吃掉这点余量.
///
/// 想调本值: 先重跑
/// `cargo test --release -- --ignored measure_tolerance_headroom --nocapture`,
/// 别拿上面那 156 行说事. 本值与 `ACCEPT_TOLERANCE` 是同一个数; 判定已改为"容限在
/// 量化之前加" (见 `quality::ACCEPT_TOLERANCE`), 抬它不再会让判定值掉格.
///
/// 安全边界: 放行量是 `本值 × (1 + magnitude)`, 随行量级变化. 实测的最大 LP 侧
/// 放行量见 `quality::ACCEPT_TOLERANCE` 那张表 (本 crate 唯一真源) —— 约 2.0e-6
/// 指标单位, 比化验 0.01 的分辨率细约 3.7 个数量级, 拒收线仍是硬墙.
///
/// 注意**别拿那张表里"复核侧放行量"那一行来读本常量**: 两者量级口径不同, 复核侧取
/// 界本身, 本常量取 `Σ|aᵢxᵢ|`(行系数相对绑定值的平均绝对偏差), 数值差着四五倍.
///
/// 解后复核 (`quality::ACCEPT_TOLERANCE`) 共用本值, 这是刻意的: 两边判的是同一件
/// 事, 各写一个数就会重演"LP 认、复核不认"那个缺陷.
pub(crate) const FEASIBILITY_TOLERANCE: f64 = 1e-7;
const OUTPUT_RATIO_TOLERANCE: f64 = 1e-5;
/// 验算配比与配比下限比较时容许的浮点误差 (占比).
pub(crate) const MIN_RATIO_TOLERANCE: f64 = 1e-9;
/// 解后复核没过时逐级收紧重解的幅度: 每行界往里收 `本值 × (1 + 行量级)`, 行量级取
/// 行系数与界的最大绝对值. 最大一级 1e-5 在灰分行上约 1e-4 指标单位, 仍比化验 0.01 的
/// 分辨率细两个数量级.
const POSTCHECK_TIGHTEN_STEPS: [f64; 2] = [1e-6, 1e-5];
/// 合同与煤池确实冲突时的 reason. 前端与历史记录都按原文展示, 不要改字.
const CONFLICT_REASON: &str = "约束冲突, LP 不可行";

/// LP 没解出可用配方的原因. 三种必须分开报: 说成"约束冲突"会让用户去放宽一份
/// 也许本来可行的合同; 后两种都是"没算出可靠结论", 置 undetermined.
#[derive(Debug, Clone, PartialEq)]
enum LpFailure {
    /// 求解器证实不可行 (不可行证书).
    Infeasible,
    /// 求解器没算出结论 (迭代用尽 / 数值错误 / 解过不了约束复核), 带上原因.
    Numerical(String),
    /// LP 有解, 但那个解没过解后 Hard 复核 (带没过复核的指标). 合同与煤池
    /// 并未被证实冲突 —— 可能真有可行配方, 只是这次没求出来.
    PostCheck(Vec<String>),
}

impl LpFailure {
    fn reason(&self) -> String {
        match self {
            LpFailure::Infeasible => CONFLICT_REASON.into(),
            LpFailure::Numerical(detail) => {
                format!("求解器没有算出可靠结论 ({detail}), 无法判定合同是否可行")
            }
            LpFailure::PostCheck(indicators) => format!(
                "求解器给出了解, 但解后复核{}不达标, 无法判定合同是否可行",
                indicators.join("、")
            ),
        }
    }
}

/// 求解入口. 请求带 `fixed_ratios` 时是验算: 按给定配比出成本与体检, 不求最优.
///
/// `ok` 只表示是否得到配方；可信度由 `quality_status` 表示。
pub fn solve(request: &BlendRequest) -> BlendResult {
    // 方向忽略的一侧 (Upper 的 min / Lower 的 max) 在入口归一化一次, 之后估价并入、
    // 整铲、稳健性重解、求解与验算全都只看归一化值.
    let normalized = crate::quality::normalize_ignored_sides(request);
    let request = normalized.as_ref().unwrap_or(request);
    // 无报价的煤按估算价并入煤池 (价格因子 estimate_unpriced); 煤价对比仍按原请求评估.
    let (priced, note) = match crate::price_factor::with_estimated_prices(request) {
        Ok(Some((priced, note))) => (Some(priced), Some(note)),
        Ok(None) => (None, None),
        Err(reason) => (None, Some(reason)),
    };
    let lp_request = priced.as_ref().unwrap_or(request);
    // 一铲最小量 (shovel_tons) 在这里套一层分支定界与凑整铲; 没给时就是一次普通求解.
    let mut result = crate::shovel::solve(lp_request, &solve_internal);
    confirm_relax_targets(lp_request, &mut result);
    result.warnings.extend(note);
    if let Some(config) = &request.price_robustness {
        // 验算模式没有"最优"可言; 无解也无从谈稳不稳.
        if result.ok && request.fixed_ratios.is_none() {
            // 重解同样按整铲配, 否则零改价时连续解与整铲基准就差一截, 门槛全塌到第一档.
            let plain = |trial: &BlendRequest, _diagnose: bool| solve_internal(trial, false);
            let resolve = |trial: &BlendRequest| crate::shovel::solve(trial, &plain);
            match crate::robustness::analyze(lp_request, request, &result, config, &resolve) {
                Ok((report, warnings)) => {
                    result.price_robustness = Some(report);
                    result.warnings.extend(warnings);
                }
                Err(reason) => result.warnings.push(reason),
            }
        }
    }
    // 煤价对比按原请求评估: 拿到结果 (含无解) 后统一挂上.
    crate::price_factor::attach(request, &mut result);
    result
}

/// `diagnose = false` 的那一路是给 [`relax_target`] 的试解用的: 它要拿真流程验证
/// "合同改成这个数到底解不解得出来", 但自己不能再触发诊断 —— 否则诊断里试解、
/// 试解里又诊断, 一层套一层.
fn solve_internal(request: &BlendRequest, diagnose: bool) -> BlendResult {
    if let Err(reason) = validate_request(request) {
        return BlendResult::infeasible(&reason, Vec::new());
    }

    let mut warnings = Vec::new();
    let active_specs: Vec<&Spec> = request.specs.iter().filter(|spec| spec.enabled).collect();
    // 价格因子里只评估、不进 LP 的煤: 只用来算配煤价值.
    // 校验不过就不用 (price_factor::attach 会告警), 配方不受影响.
    let extras: &[Coal] = request
        .price_factor
        .as_ref()
        .filter(|_| crate::price_factor::validate_extra_coals(request).is_ok())
        .map_or(&[], |factor| factor.extra_coals.as_slice());

    // 只有 Hard/Priced 约束会剔除缺字段煤；Soft/Advisory 不能改变候选煤池。
    // Priced 同样入列: 它的拒收线是 LP 硬行, 缺输入时无法建约束, 必须和 Hard 一样剔煤。
    // BTreeSet 而不是 HashSet: 下面要把缺的指标拼进警告文字, 迭代顺序必须每次相同.
    let required: BTreeSet<String> = active_specs
        .iter()
        .filter(|spec| matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced))
        .flat_map(|spec| {
            if spec.indicator == "petro" {
                vec![]
            } else if spec.indicator == "CSR" {
                vec!["V", "G", "Y"]
            } else {
                vec![spec.indicator.as_str()]
            }
        })
        .map(str::to_owned)
        .collect();

    let mut kept = Vec::new();
    for coal in &request.coals {
        let mut missing: Vec<&String> = required
            .iter()
            .filter(|indicator| !coal.has(indicator))
            .collect();
        // 按指标的固定顺序 (硫、灰、挥发分…) 列出, 与界面一致; 不认识的排最后.
        missing.sort_by_key(|indicator| {
            INDICATORS
                .iter()
                .position(|known| known == indicator)
                .unwrap_or(INDICATORS.len())
        });
        if missing.is_empty() {
            // 自身化验值越过采购合同拒收线的煤根本收不进来, 与缺指标同样剔出煤池.
            match cif_eff(coal) {
                Err(reason) => warnings.push(format!(
                    "剔除 {}: {} 实测 {} 越过采购合同拒收线 {}",
                    coal.name,
                    label_zh(&reason.indicator),
                    reason.value,
                    reason.reject
                )),
                Ok(_) => {
                    // 缺化验值的采购条款只是算不出扣款, 不该废掉这个煤 —— 全局模板下
                    // 化验单缺项是常态. 留煤, 但要让用户知道这几项没计进扣款.
                    let skipped = clauses_missing_assay(coal);
                    if !skipped.is_empty() {
                        warnings.push(format!(
                            "{}: 采购条款缺化验值 {}, 本次不计买入扣款",
                            coal.name,
                            skipped
                                .iter()
                                .map(|indicator| label_zh(indicator))
                                .collect::<Vec<_>>()
                                .join("/")
                        ));
                    }
                    kept.push(coal);
                }
            }
        } else {
            warnings.push(format!(
                "剔除 {}: 缺指标 {}",
                coal.name,
                missing
                    .iter()
                    .map(|indicator| label_zh(indicator))
                    .collect::<Vec<_>>()
                    .join("/")
            ));
        }
    }
    if kept.is_empty() {
        return BlendResult::infeasible("无可用煤", warnings);
    }
    // 缺 Hard/Priced 所需指标的 extra 煤建不出约束列, 算不出配煤价值, 静默跳过.
    let extras: Vec<&Coal> = extras
        .iter()
        .filter(|coal| required.iter().all(|indicator| coal.has(indicator)))
        .collect();

    let formulas = build_formulas(&kept);
    if let Some(spec) = active_specs
        .iter()
        .find(|spec| {
            matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced)
                && spec.indicator != "petro"
                && !formulas.contains_key(&spec.indicator)
        })
        .copied()
    {
        let reason = format!("{}缺少可用输入", label_zh(&spec.indicator));
        return BlendResult::infeasible(&reason, warnings);
    }
    if let Some(fixed) = &request.fixed_ratios {
        return evaluate_fixed(&kept, &active_specs, request, &formulas, fixed, warnings);
    }

    match solve_once(
        &kept,
        &active_specs,
        request,
        &formulas,
        warnings.clone(),
        &extras,
    ) {
        Ok(result) => result,
        Err(failure) => {
            if matches!(failure, LpFailure::Infeasible)
                && stamp_domain_excludes_pool(&kept, &active_specs, request, &formulas)
            {
                let mut failed = BlendResult::infeasible(
                    "满足其余合同指标的配方均超出捣固 CSR 公式适用范围，无法判定强度",
                    warnings,
                );
                failed.undetermined = true;
                return failed;
            }
            // 求解器没收敛时"LP 无解"未经证实, 但诊断只收"子问题最优值确实越过 LP 界"
            // 的项, 可行时自然落空; 真不可行时它正好指出卡在哪.
            let bounds = if diagnose {
                diagnose_infeasible(&kept, &active_specs, request, &formulas)
            } else {
                Vec::new()
            };
            // 求解器没算出结论、诊断也落空: 合同可行与否未经证实, 单独标出来.
            let undetermined = bounds.is_empty()
                && matches!(failure, LpFailure::Numerical(_) | LpFailure::PostCheck(_));
            let mut failed = BlendResult::infeasible(&failure_reason(&failure, &bounds), warnings)
                .with_infeasible_bounds(bounds);
            failed.undetermined = undetermined;
            failed
        }
    }
}

/// 其余合同可解，但加入公式适用域（仍不约束 CSR 数值）即不可行时，不能据此外推强度。
fn stamp_domain_excludes_pool(
    coals: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
) -> bool {
    let Some(stamp_index) = specs.iter().position(|spec| {
        spec.indicator == "CSR"
            && matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced)
    }) else {
        return false;
    };
    let Some(formula) = formulas.get("CSR") else {
        return false;
    };
    if formula.numerators.iter().all(|m40| valid_stamp_m40(*m40)) {
        return false;
    }
    let Some((domain, _)) = build_lp(coals, specs, request, formulas, Some(stamp_index)) else {
        return false;
    };
    if !matches!(domain.solve(), Err(LpFailure::Infeasible)) {
        return false;
    }
    let others: Vec<_> = specs
        .iter()
        .copied()
        .filter(|s| s.indicator != "CSR")
        .collect();
    build_lp(coals, &others, request, formulas, None)
        .is_some_and(|(problem, _)| problem.solve().is_ok())
}

/// 合同模型：每一列均需该指标的所有输入。
fn build_formulas(coals: &[&Coal]) -> HashMap<String, MetricFormula> {
    let mut formulas = HashMap::new();
    for indicator in INDICATORS {
        if let Some(formula) = formula_for(indicator, coals) {
            formulas.insert(indicator.into(), formula);
        }
    }
    formulas
}

/// 一条计价约束在 LP 中占用的档位列区间.
struct PricedBlock {
    indicator: String,
    /// 档位变量的起始列下标.
    offset: usize,
    /// 各档扣款率 (元/吨 per 1 指标单位), 长度即本块列数.
    rates: Vec<f64>,
}

/// 为每条计价约束追加档位列与三类行, 返回各块的列区间. 就地追加进
/// `costs`/`inequalities`/`bounds`.
///
/// **调用方必须在本函数之前写完 `costs` 的配比段**——本函数只在尾部追加档位列的
/// rate, 之后再覆写 `costs` 会把扣款率一起冲掉, 且能编译通过、只是算错钱.
fn append_priced_blocks(
    specs: &[&Spec],
    formulas: &HashMap<String, MetricFormula>,
    request: &BlendRequest,
    ratio_count: usize,
    costs: &mut Vec<f64>,
    inequalities: &mut Vec<Vec<f64>>,
    bounds: &mut Vec<f64>,
) -> Option<Vec<PricedBlock>> {
    debug_assert_eq!(
        costs.len(),
        ratio_count,
        "append_priced_blocks 必须在配比段写完后调用"
    );
    let priced: Vec<&Spec> = specs
        .iter()
        .filter(|spec| spec.enforcement == Enforcement::Priced)
        .copied()
        .collect();

    // 先分配列: 三类行都要按最终总列数补宽, 故列数必须先定下来.
    let mut blocks: Vec<PricedBlock> = Vec::new();
    for spec in &priced {
        let penalty = spec.penalty.as_ref()?;
        let rates: Vec<f64> = penalty.tiers.iter().map(|tier| tier.rate).collect();
        blocks.push(PricedBlock {
            indicator: spec.indicator.clone(),
            offset: costs.len(),
            rates: rates.clone(),
        });
        costs.extend(rates);
    }
    let total_columns = costs.len();

    for (spec, block) in priced.iter().zip(&blocks) {
        let formula = formulas.get(&spec.indicator)?;
        let penalty = spec.penalty.as_ref()?;
        let rule = acceptance_rule(spec, request.truncate_decimal);
        let margin = spec.margin.unwrap_or(0.0);

        // 合同界是精确的合同数字, 不加 margin; margin 只收紧拒收线.
        // 拒收线与合同界按同一条判定规则折成执行界; 体检 ([`within_reject`]) 按同一条规则
        // 判同一条线, 只是不带 margin.
        let (limit, reject) = match spec.direction {
            Direction::Upper => (
                executed_upper(spec.max?, &rule, 0.0),
                executed_upper(penalty.reject, &rule, margin),
            ),
            Direction::Lower => (
                executed_lower(spec.min?, &rule, 0.0),
                executed_lower(penalty.reject, &rule, margin),
            ),
            Direction::Range => return None,
        };
        let row_for = |target: f64| -> Option<(Vec<f64>, f64)> {
            let (mut row, bound) = formula.contract_row(spec.direction, target)?;
            // 补宽到总列数: build_csc 会零填充短行, 少补不会报错, 只会静默失真.
            row.resize(total_columns, 0.0);
            Some((row, bound))
        };

        // 吸收行与悬崖行只差档位列上那一串 -1: 有 -1 才能"花钱买超标",
        // 没有 -1 就是无人承接的硬墙. 这一处差异即"可计价"与"拒收"的全部分界.
        if formula.method != EvaluationMethod::StampCharging {
            let (mut row, bound) = row_for(limit)?;
            for index in 0..block.rates.len() {
                row[block.offset + index] = -1.0;
            }
            inequalities.push(row);
            bounds.push(bound);
        }
        // 捣固计价由 stamp_pricing 在 M40 子区间建立吸收行。
        // 档宽行: 末档无上限, 不生成.
        for (index, tier) in penalty.tiers.iter().enumerate() {
            if let Some(width) = tier.width {
                let mut row = vec![0.0; total_columns];
                row[block.offset + index] = 1.0;
                inequalities.push(row);
                bounds.push(width);
            }
        }

        let (row, bound) = row_for(reject)?;
        inequalities.push(row);
        bounds.push(bound);
    }
    Some(blocks)
}

/// 从解向量里按块读回各指标的扣款额 (元/吨).
/// 按指标名排序的映射: 键序固定, 下游对值求和的顺序才固定.
fn read_back_penalties(blocks: &[PricedBlock], solution: &[f64]) -> BTreeMap<String, f64> {
    blocks
        .iter()
        .map(|block| {
            let amount: f64 = block
                .rates
                .iter()
                .enumerate()
                .map(|(index, rate)| rate * solution[block.offset + index].max(0.0))
                .sum();
            (block.indicator.clone(), amount)
        })
        .collect()
}

/// 一条约束在 LP 里真正执行的界, 每项 = (方向, 合同界, LP 界).
///
/// 合同界是合同白纸黑字那个数, 给人看; LP 界还折算了合同判定规则 (截断/四舍五入)
/// 与安全余量 margin —— Upper 减 margin, Lower 加 margin. Range 拆成上下两条.
///
/// Hard 的硬界是合同 min/max; Priced 的合同界并不硬 (超了按档位折成扣款),
/// 真正硬的是拒收线, 故返回拒收线 —— 与 [`append_priced_blocks`] 的悬崖行必须是
/// 同一条线, 改一处必须改另一处.
///
/// 建 Hard 行与不可行诊断共用本函数: 两处各写一遍, 符号或 margin 迟早漂移.
fn enforced_bounds(spec: &Spec, request: &BlendRequest) -> Vec<(Direction, f64, f64)> {
    let (upper_source, lower_source) = match spec.enforcement {
        Enforcement::Hard => (
            matches!(spec.direction, Direction::Upper | Direction::Range)
                .then_some(spec.max)
                .flatten(),
            matches!(spec.direction, Direction::Lower | Direction::Range)
                .then_some(spec.min)
                .flatten(),
        ),
        Enforcement::Priced => {
            let reject = spec.penalty.as_ref().map(|penalty| penalty.reject);
            match spec.direction {
                Direction::Upper => (reject, None),
                Direction::Lower => (None, reject),
                // validate_request 已挡掉 Priced + Range.
                Direction::Range => (None, None),
            }
        }
        // 不进 LP, 谈不上"执行的界".
        Enforcement::Soft | Enforcement::Advisory => return Vec::new(),
    };

    let rule = acceptance_rule(spec, request.truncate_decimal);
    let margin = spec.margin.unwrap_or(0.0);
    let mut limits = Vec::new();
    if let Some(maximum) = upper_source {
        let enforced = executed_upper(maximum, &rule, margin);
        limits.push((Direction::Upper, maximum, enforced));
    }
    if let Some(minimum) = lower_source {
        let enforced = executed_lower(minimum, &rule, margin);
        limits.push((Direction::Lower, minimum, enforced));
    }
    limits
}

/// 反解"合同上那个数要改成多少才真能解出配方", 并**逐档真解一遍**确认.
///
/// 两件事都不能省:
///
/// 一, 不能用差值推. `effective_upper`/`effective_lower` 把合同界折成执行界是阶梯
/// 函数, 按 1/10^decimals 跳档, 合同界在同一档内挪动执行界一动不动. 拿"差多少"去
/// 放宽, 两个方向都会落回原档 —— 截断向要够到 11.3125 却只放宽到 11.2126, 四舍五入
/// 向要够到 10.06 却只放宽到 10.06, 执行界都没挪窝.
///
/// 二, 光算对判定规则这一层还不够, 必须真解. 放宽某项之后, 最低成本解会把这项顶到
/// 新界上 (便宜煤总是更差), 于是最优点正好落在界上, 只差浮点收敛那一丝 —— 认不认
/// 由容限说了算. 两边的容限曾经不是一回事: LP 用相对判据, 解后复核用绝对 1e-8,
/// 实测过 A≤11.3 时解落在界外 1.05e-8, LP 认、复核不认, 整单被判不可行, relax_to
/// 只好再让一档给到 11.4. 现在两边共用 `FEASIBILITY_TOLERANCE`, 那一档不再白丢.
///
/// 口径统一了也仍要真解: 最优点照旧落在新界上, 求解器给的解过不过约束复核与体检,
/// 只有解出来才知道.
///
/// 所以这里逐档往外试, 每档都跑一遍真流程 (`diagnose = false`, 防止试解里再诊断),
/// 第一个真解得出配方的档位才是答案.
///
/// 全都试不通就返回 `None` —— **不拿没试过的数充数**. 界面照着这个数承诺
/// "改成它就能解出配方", 给不出就得让界面说给不出.
fn relax_target(
    spec: &Spec,
    request: &BlendRequest,
    direction: Direction,
    achievable: f64,
) -> Option<f64> {
    let rule = acceptance_rule(spec, request.truncate_decimal);
    let margin = spec.margin.unwrap_or(0.0);
    let tolerance = rule.tolerance.max(0.0);
    let fits = |bound: f64| match direction {
        Direction::Upper => executed_upper(bound, &rule, margin) >= achievable,
        Direction::Lower => executed_lower(bound, &rule, margin) <= achievable,
        Direction::Range => false,
    };
    let (target, sign) = match direction {
        Direction::Upper => (achievable + margin, 1.0),
        _ => (achievable - margin, -1.0),
    };

    let (start, step) = match rule.decimals.filter(|_| rule.mode != AcceptanceMode::Raw) {
        Some(_) => {
            let aligned = match direction {
                Direction::Upper => grid_floor(target, &rule),
                _ => grid_ceil(target, &rule),
            };
            (aligned, quantum(&rule))
        }
        // Raw: 执行界 = 合同界 ± tolerance, 连续可逆; 步长只用来兜浮点边界.
        // "非 Raw 却没有 decimals"也落到这里, 但 validate_request 会先把那种规则挡掉;
        // 万一漏进来, 每档都 fits 不过, 结果是 None —— 退化成"说不出该填几", 不会编数.
        None => (
            target - sign * tolerance,
            4.0 * f64::EPSILON * target.abs().max(1.0),
        ),
    };

    for offset in 0..=RELAX_SEARCH_STEPS {
        let candidate = start + sign * step * f64::from(offset);
        // 先过判定规则这一关: 连执行界都容不下 achievable 的档位, 不必浪费一次求解.
        if !fits(candidate) {
            continue;
        }
        if solve_internal(
            &request_with_bound(request, spec, direction, candidate),
            false,
        )
        .ok
        {
            return Some(candidate);
        }
    }
    None
}

/// 逐项诊断里的放宽建议, 按用户实际走的那条流程再兑现一遍.
///
/// 整铲配煤还要按完整流程试解一次。
fn confirm_relax_targets(request: &BlendRequest, result: &mut BlendResult) {
    if result.ok || request.shovel_tons.is_none() {
        return;
    }
    // 每次试解都走整铲配煤的完整流程, 线上规模的煤池一次要几十
    // 毫秒。给整个请求一个试解次数的总预算: 用完了剩下的建议就说给不出。按次数而不按时间限,
    // 是因为同一个请求的输出不能随机器快慢变。
    let budget = std::cell::Cell::new(RELAX_CONFIRM_BUDGET);
    let solves = |trial: &BlendRequest| -> Option<bool> {
        budget.set(budget.get().checked_sub(1)?);
        let plain = |inner: &BlendRequest, _diagnose: bool| solve_internal(inner, false);
        Some(crate::shovel::solve(trial, &plain).ok)
    };
    for bound in &mut result.infeasible_bounds {
        let Some(first) = bound.relax_to else {
            continue;
        };
        bound.relax_to = request
            .specs
            .iter()
            .find(|spec| spec.enabled && spec.indicator == bound.indicator)
            .and_then(|spec| widen_until_solved(spec, request, bound.direction, first, &solves));
    }
}

/// 一个请求里, 兑现放宽建议最多试解多少次 (所有问题项合计)。
///
/// 多数建议第一次试解就成立; 要往外找的, 两位小数的项探到头再二分收回约 20 次。
const RELAX_CONFIRM_BUDGET: u32 = 48;

/// 往外找放宽档位至少探多少格。
const RELAX_WIDEN_MIN_CELLS: f64 = 256.0;

/// 往外找放宽档位至少探多远 (占建议数自身量级的比例)。只按格数算的话, 小数位细的项探不了
/// 多远 (三位小数的 256 格只有 0.256)。
const RELAX_WIDEN_REACH: f64 = 0.2;

/// 按原值判定的项没有格子: 往外找时按合同上常见的写法, 0.01 一步.
const RAW_RELAX_SCALE: f64 = 100.0;

/// 从 `first` 起往放宽的方向找第一个 "完整流程真解得出" 的档位。
///
/// 先试 `first` 本身 (多数建议本来就成立, 只多解这一次); 不成立就按格翻倍往外探, 探到
/// 解得出的一档后二分收回, 给最小的那一档。返回的数一定是真解过的; 探到头都解不出、或试解
/// 预算在探到之前用完, 给 None。`solves` 返回 None 表示预算用完。
fn widen_until_solved(
    spec: &Spec,
    request: &BlendRequest,
    direction: Direction,
    first: f64,
    solves: &impl Fn(&BlendRequest) -> Option<bool>,
) -> Option<f64> {
    let attempt = |bound: f64| solves(&request_with_bound(request, spec, direction, bound));
    if attempt(first)? {
        return Some(first);
    }
    let sign = match direction {
        Direction::Upper => 1.0,
        Direction::Lower => -1.0,
        Direction::Range => return None,
    };
    let rule = acceptance_rule(spec, request.truncate_decimal);
    // 档位用 "整数格 / 每单位格数" 算, 不用 first + 步长 × n: 后者会攒出浮点零头.
    let (scale, base) = match rule.decimals.filter(|_| rule.mode != AcceptanceMode::Raw) {
        // first 是 relax_target 在格线上取的.
        Some(_) => {
            let scale = (1.0 / quantum(&rule)).round();
            (scale, (first * scale).round())
        }
        // 按原值: first 一般不在 0.01 的格上, 起点取它里侧最近的一格, 往外第一步就越过它.
        None => {
            let scaled = first * RAW_RELAX_SCALE;
            let inner = if sign > 0.0 {
                scaled.floor()
            } else {
                scaled.ceil()
            };
            (RAW_RELAX_SCALE, inner)
        }
    };
    let candidate = |steps: f64| (base + sign * steps) / scale;
    let farthest =
        RELAX_WIDEN_MIN_CELLS.max((RELAX_WIDEN_REACH * first.abs().max(1.0) * scale).ceil());

    // 翻倍往外探: 1, 2, 4, … 格, 最后一档正好落在最远处.
    let (mut failed, mut steps) = (0.0, 1.0);
    let mut solved = loop {
        if attempt(candidate(steps))? {
            break steps;
        }
        if steps >= farthest {
            return None;
        }
        failed = steps;
        steps = (steps * 2.0).min(farthest);
    };
    // 二分只在 "这一档解得出" 时才往里收, 所以留下的那一档一定真解过; 预算用完就停在已经
    // 解出的那一档 (不是最小的, 但照着改确实解得出).
    while solved - failed > 1.0 {
        let middle = failed + ((solved - failed) / 2.0).floor();
        match attempt(candidate(middle)) {
            Some(true) => solved = middle,
            Some(false) => failed = middle,
            None => break,
        }
    }
    Some(candidate(solved))
}

/// 放宽档位最多往外试几档. 判定规则本身最多差两档 (Round 最坏情况
/// `effective_upper(b) >= b − 量子/2 − eps`), 余下的留给"落在界上、解后复核不认"
/// 那种需要再让一档的情况.
const RELAX_SEARCH_STEPS: u8 = 6;

/// 把某条 spec 的界改成 `bound` 之后的请求副本, 供试解用.
///
/// 与展示口径一致: Priced 改的是拒收线 (它才是硬的), 其余改合同上下界.
///
/// 按 indicator 认人: 之所以不会误伤第二条同指标的约束, 是因为 `validate_request`
/// 已拒绝"同一指标出现两条启用的 spec". 那条校验松掉的话, 这里会一次改多条.
fn request_with_bound(
    request: &BlendRequest,
    target: &Spec,
    direction: Direction,
    bound: f64,
) -> BlendRequest {
    let mut relaxed = request.clone();
    for spec in relaxed
        .specs
        .iter_mut()
        .filter(|spec| spec.enabled && spec.indicator == target.indicator)
    {
        if let (Enforcement::Priced, Some(penalty)) = (spec.enforcement, spec.penalty.as_mut()) {
            penalty.reject = bound;
            continue;
        }
        match direction {
            Direction::Upper => spec.max = Some(bound),
            Direction::Lower => spec.min = Some(bound),
            Direction::Range => {}
        }
    }
    relaxed
}

/// 组装 LP: Hard 行 + 计价档位块 + 单煤配比下限.
///
/// 不可行诊断复用它: `relaxed` 指定那条被松开的 spec 在 `specs` 里的下标 (松开的是
/// Hard 的上下界行 / Priced 的整个档位块), 得到的就是"少了这条界"的同一个问题, 不必
/// 另写一套建模代码.
fn build_lp(
    coals: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    relaxed: Option<usize>,
) -> Option<(LpProblem, Vec<PricedBlock>)> {
    let count = coals.len();
    // 买入侧扣款与水分折算已折进成本系数; 越拒收线的煤在候选筛选阶段已剔除, 此处兜底用报价.
    let mut costs: Vec<f64> = coals.iter().map(|coal| cif_eff_or_quoted(coal)).collect();
    let mut inequalities = Vec::new();
    let mut bounds = Vec::new();

    let bounded: Vec<&Spec> = specs
        .iter()
        .enumerate()
        .filter(|(index, spec)| Some(*index) != relaxed && spec.indicator != "petro")
        .map(|(_, spec)| *spec)
        .collect();

    // 诊断放宽 CSR 时也保留公式适用域，防止把上升支以外的配方当作可达极值。
    if specs.iter().any(|s| {
        s.indicator == "CSR" && matches!(s.enforcement, Enforcement::Hard | Enforcement::Priced)
    }) {
        let formula = formulas.get("CSR")?;
        for (row, bound) in [
            formula.lower_constraint(stamp_m40_for_csr(0.0)),
            formula.upper_constraint(STAMP_PEAK_M40),
        ] {
            inequalities.push(row);
            bounds.push(bound);
        }
    }
    for spec in bounded
        .iter()
        .filter(|spec| spec.enforcement == Enforcement::Hard)
    {
        let formula = formulas.get(&spec.indicator)?;
        for (direction, _, limit) in enforced_bounds(spec, request) {
            let (row, bound) = formula.contract_row(direction, limit)?;
            inequalities.push(row);
            bounds.push(bound);
        }
    }
    let blocks = append_priced_blocks(
        &bounded,
        formulas,
        request,
        count,
        &mut costs,
        &mut inequalities,
        &mut bounds,
    )?;
    // 单煤配比下限 xᵢ ≥ lᵢ, 写成 −xᵢ ≤ −lᵢ. 放在最后, 不打乱前面各行的顺序.
    // 被剔出煤池的煤不在 coals 里, 它的下限随之不生效.
    for (column, coal) in coals.iter().enumerate() {
        if let Some(floor) = request
            .min_ratios
            .get(&coal.name)
            .filter(|floor| **floor > 0.0)
        {
            let mut row = vec![0.0; count];
            row[column] = -1.0;
            inequalities.push(row);
            bounds.push(-floor);
        }
    }
    let total_columns = costs.len();

    Some((
        LpProblem {
            ratio_count: count,
            n: total_columns,
            c: costs,
            a_ub: inequalities,
            b_ub: bounds,
        },
        blocks,
    ))
}

/// LP 不可行时逐项定位真凶.
///
/// 做法: 对每条进入 LP 的硬性约束, 重建一个"只删掉它自己那几行"的子问题, 目标换成
/// 该指标本身 —— Upper 求最小, Lower 求最大.
///
/// 逻辑: 整体不可行而子问题可行时, 子问题的最优值**必然**越过被删掉的那条界. 否则
/// 那个解同时满足"其余全部约束"和"这条界", 整体问题就可行了 —— 与前提矛盾. 所以
/// 每条子问题可解的约束都是带确定数字的真凶: 单独把它放宽到最优值就能求出配方.
///
/// 但 `solve_once` 返回 Err 不止"LP 无解"一种原因 (还有解后 Hard 复核判 Fail),
/// 那时上面的前提不成立, 推理会凭空指认无辜约束. 所以最后仍显式复核"最优值确实越过
/// LP 界"才计入 —— LP 可行时这一复核必然全部落空, 诊断自动退化成空表.
///
/// 全部子问题都不可行 ⇒ 放宽任何单独一项都不够, 冲突至少牵涉两条约束 (或煤池本身).
/// 此时返回空表, 由调用方如实告诉用户, 而不是硬凑一个真凶.
fn diagnose_infeasible(
    coals: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
) -> Vec<InfeasibleBound> {
    let mut culprits = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        let limits = enforced_bounds(spec, request);
        if limits.is_empty() {
            continue;
        }
        let rule = acceptance_rule(spec, request.truncate_decimal);
        let Some(formula) = formulas.get(&spec.indicator) else {
            continue;
        };
        let Some((problem, _)) = build_lp(coals, specs, request, formulas, Some(index)) else {
            continue;
        };
        for (direction, required, enforced) in limits {
            let Some(achievable) = problem.optimize_indicator(formula, direction) else {
                continue;
            };
            // 判据用 LP 实际执行的界: 越界与否是 LP 说了算.
            // 两条界都要带出去 —— 合同界是用户在合同上认得的那个数, 执行界才是真正
            // 卡住这一单的线. 有 margin 时两者能差出一整个安全余量, 只报合同界的话,
            // 界面会出现"要求 ≤9, 最好能做到 9"这种看着已经达标、却被说成是元凶的行.
            // 与体检同一个放行量: 体检判 Fail 的值, 这里必须也认它越了界, 否则报出
            // "约束冲突"却一项都指认不出来.
            let slack = judging_allowance(achievable, enforced, &rule);
            let violated = match direction {
                Direction::Upper => achievable > enforced + slack,
                Direction::Lower => achievable + slack < enforced,
                Direction::Range => false,
            };
            if violated {
                culprits.push(InfeasibleBound {
                    indicator: spec.indicator.clone(),
                    label_zh: label_zh(&spec.indicator).into(),
                    direction,
                    required,
                    enforced,
                    margin: spec.margin.unwrap_or(0.0),
                    achievable,
                    relax_to: relax_target(spec, request, direction, achievable),
                });
            }
        }
    }
    culprits
}

fn solve_once(
    coals: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    warnings: Vec<String>,
    extras: &[&Coal],
) -> Result<BlendResult, LpFailure> {
    let count = coals.len();
    let (problem, blocks) =
        build_lp(coals, specs, request, formulas, None).ok_or(LpFailure::Infeasible)?;
    let stamp_block = blocks.iter().find(|block| block.indicator == "CSR");
    let solve_base = |problem: &LpProblem| {
        if let Some(block) = stamp_block {
            let spec = specs
                .iter()
                .find(|s| s.indicator == "CSR")
                .ok_or(LpFailure::Infeasible)?;
            stamp_pricing::solve(
                problem,
                block,
                spec,
                &formulas["CSR"],
                request.truncate_decimal,
            )
        } else {
            problem.solve()
        }
    };
    let petro = specs.iter().copied().find(|spec| {
        spec.indicator == "petro"
            && matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced)
    });
    let mut warnings = warnings;
    let select_grain = |ratios: &[f64]| output_grain(specs, request, formulas, ratios, coals);
    let (solution, objective, tightened) = if let Some(spec) = petro {
        let grain = |ratios: &[f64]| select_grain(ratios).unwrap_or(OUTPUT_RATIO_TOLERANCE);
        reflectance::solve(
            &problem,
            coals,
            spec,
            request,
            &solve_base,
            &grain,
            &mut warnings,
        )?
    } else {
        solve_base(&problem)?
    };
    let ratios = solution[..count].to_vec();
    // 输出配方的占比门槛: 截掉零头会让配方判不达标时, 把达标所需的零头煤留在配方里.
    // 收紧重解挤出来的解连完整的都判不达标, 就不算解出; 首次求解的照旧走下面的 Hard 复核.
    let grain = match select_grain(&ratios) {
        Some(grain) => grain,
        None if tightened || stamp_block.is_some() => {
            return Err(LpFailure::Numerical("解按输出配方复核不达标".into()));
        }
        None => OUTPUT_RATIO_TOLERANCE,
    };
    let mut penalty_by_indicator = read_back_penalties(&blocks, &solution);
    if let Some(spec) = petro.filter(|s| s.enforcement == Enforcement::Priced) {
        if let Some(sigma) = reflectance::sigma(coals, &ratios, grain) {
            penalty_by_indicator.insert("petro".into(), reflectance::penalty(spec, sigma, request));
        }
    }
    let mut result = assemble_result(
        coals,
        specs,
        request,
        formulas,
        &ratios,
        grain,
        &penalty_by_indicator,
        warnings,
    );
    // LP 给出的配方若在复算里越了 Hard 界, 视同无解, 交上层报失败.
    // 这是"有解但解不过关", 不是"求解器证实不可行": 交 PostCheck, 由上层如实说
    // 没算出可靠结论. 验算不走这里: 用户给定的配方超标要逐项报出来, 不能吞掉.
    let hard_failed: Vec<String> = specs
        .iter()
        .filter(|spec| spec.enforcement == Enforcement::Hard)
        .filter(|spec| {
            result.indicator_check.iter().any(|check| {
                check.indicator == spec.indicator
                    && (check.status == EvaluationStatus::Fail
                        || (check.evaluated_value.is_none() && spec.indicator != "petro"))
            })
        })
        .map(|spec| label_zh(&spec.indicator).to_string())
        .collect();
    if !hard_failed.is_empty() {
        return Err(LpFailure::PostCheck(hard_failed));
    }
    // 配煤价值给煤价对比卡与价格稳健性 (挑离入选最近的煤) 用; 两者都不要时不多解一次 LP,
    // 结果与以前逐字节一致.
    if (request.price_factor.is_some() || request.price_robustness.is_some())
        && (petro.is_none()
            || coals
                .iter()
                .all(|coal| reflectance::moments(coal).is_none()))
    {
        let priced_m40 = stamp_block.map(|_| formulas["CSR"].proxy_value(&ratios));
        result.blend_values = blend_values(specs, request, coals, extras, objective, priced_m40);
    }
    Ok(result)
}

/// 输出配方里留哪些煤的占比门槛 (占比 > 门槛的才进 `recipe` 与订单).
///
/// 默认 `OUTPUT_RATIO_TOLERANCE`: 再小的份额是求解残差. 但合同卡在判定边缘时, 解可能靠一种
/// 占比不到十万分之一的煤才达标; 把它截掉, 输出的配方照着验算就不达标了. 这时从大到小把零头
/// 煤一种种放回, 取刚好让输出配方达标的门槛 —— 输出的配方必须自己经得起验算. 留下来的零头煤
/// 在按整铲配时会被分支定界看见: 要么去掉, 要么给足一铲.
///
/// 连完整的解都判不达标时返回 None.
fn output_grain(
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    ratios: &[f64],
    coals: &[&Coal],
) -> Option<f64> {
    // 用户显式指定了正配比下限，该煤便不是可丢弃的求解残差。
    let default_grain = coals
        .iter()
        .zip(ratios)
        .filter(|(coal, ratio)| {
            **ratio > 0.0
                && request
                    .min_ratios
                    .get(&coal.name)
                    .is_some_and(|floor| *floor > 0.0)
        })
        .fold(OUTPUT_RATIO_TOLERANCE, |grain, (_, ratio)| {
            grain.min(ratio.next_down())
        });
    let fails = |grain: f64| output_recipe_fails(specs, request, formulas, ratios, grain);
    if !fails(default_grain) {
        return Some(default_grain);
    }
    let mut dust: Vec<f64> = ratios
        .iter()
        .copied()
        .filter(|ratio| *ratio > 0.0 && *ratio <= default_grain)
        .collect();
    dust.sort_by(|left, right| right.total_cmp(left));
    // 门槛取"刚好小于这份零头", 它和比它大的都留下.
    dust.into_iter()
        .map(f64::next_down)
        .find(|grain| !fails(*grain))
}

/// 按门槛取出输出配方 (去掉零头后重新归一化), 看 Hard 约束与计价拒收线有没有判不达标的.
/// 用的是合同判定 (与验算路径同一个 `check_value`), 不是 LP 的执行界: 回答的是"照着输出的
/// 配方配, 验算过不过".
fn output_recipe_fails(
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    ratios: &[f64],
    grain: f64,
) -> bool {
    let mut recipe: Vec<f64> = ratios
        .iter()
        .map(|ratio| if *ratio > grain { *ratio } else { 0.0 })
        .collect();
    let total: f64 = recipe.iter().sum();
    if !total.is_finite() || total <= 0.0 {
        return true;
    }
    for ratio in &mut recipe {
        *ratio /= total;
    }
    specs
        .iter()
        .filter(|spec| matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced))
        .filter(|spec| spec.indicator != "petro")
        .any(|spec| {
            let Some(value) = formulas
                .get(&spec.indicator)
                .and_then(|formula| formula.evaluate(&recipe))
            else {
                return true;
            };
            let outcome = check_value(value, Some(spec), request.truncate_decimal, true);
            if outcome.status != EvaluationStatus::Fail {
                return false;
            }
            // 计价项超合同界是预期行为 (已折算成扣款), 越过拒收线才算不达标; 与体检同一个口径.
            if spec.enforcement == Enforcement::Priced {
                return !within_reject(spec, value, request.truncate_decimal);
            }
            true
        })
}

/// 计价项是否还在拒收线以内. 输出配方复核与体检共用.
///
/// 拒收线和合同界一样是合同上的数字, 按同一条判定规则判: 判定值 (按这一项的规则截断 /
/// 四舍五入后的值) 越过 `penalty.reject` 才算越线; 按原值判定的项就是原值比拒收线.
/// 做法是把拒收线当成这一项的界, 走判一个值的同一个入口 [`check_value`] —— 取舍、放行量
/// 都只在 `quality.rs` 里, 这里不另写一遍.
///
/// LP 的悬崖行 ([`append_priced_blocks`]) 是同一条线按同一条规则折成的执行界, 再减去
/// 安全余量 `margin`. 余量是内部的保守量, 只留在 LP 那一侧: LP 比这里严可以, 反过来
/// 不行 —— 那样求解给出的配方会被自己的体检判越线.
fn within_reject(spec: &Spec, value: f64, legacy_truncate: bool) -> bool {
    let Some(penalty) = &spec.penalty else {
        return false;
    };
    let (min, max) = match spec.direction {
        Direction::Upper => (None, Some(penalty.reject)),
        Direction::Lower => (Some(penalty.reject), None),
        // validate_request 已挡掉 Priced + Range.
        Direction::Range => return false,
    };
    let line = Spec {
        indicator: spec.indicator.clone(),
        direction: spec.direction,
        min,
        max,
        enabled: true,
        margin: None,
        acceptance: spec.acceptance.clone(),
        enforcement: Enforcement::Hard,
        penalty: None,
    };
    check_value(value, Some(&line), legacy_truncate, true).status != EvaluationStatus::Fail
}

/// 配煤价值 = 每种煤的盈亏平衡到厂价: 列 j 检验数为 0 时的成本 c_j* = −(z₀ + Σ a_rj·z_r).
///
/// 只评估的 extra 煤也要算, 所以在"入 LP 的煤 + extra 煤"上重建同一个 LP (同一个
/// `build_lp`, 不另写一套行), 再加 x_extra ≤ 0 把 extra 列钉死在 0: 最优解与本轮完全
/// 相同, 对偶仍对应本轮配方, 而 extra 列也有了自己的约束系数. 钉死行的对偶不计入.
///
/// 扩展后复核最优成本。
///
/// 这是**边际**价值 (少量掺入时成立), 买多了约束松开, 每吨价值会下降. 对偶退化时
/// (如没有约束卡住, 所有煤都等于最便宜那种的价) 对偶解不唯一, 内点法给的是解集中部的一个.
fn blend_values(
    specs: &[&Spec],
    request: &BlendRequest,
    coals: &[&Coal],
    extras: &[&Coal],
    objective: f64,
    priced_m40: Option<f64>,
) -> BTreeMap<String, f64> {
    let union: Vec<&Coal> = coals.iter().chain(extras).copied().collect();
    let union_formulas = build_formulas(&union);
    let count = coals.len();
    let Some((mut problem, blocks)) = build_lp(&union, specs, request, &union_formulas, None)
    else {
        return BTreeMap::new();
    };
    if let Some(m40) = priced_m40 {
        let block = blocks.iter().find(|b| b.indicator == "CSR");
        let limit = specs
            .iter()
            .find(|s| s.indicator == "CSR")
            .and_then(|s| stamp_pricing::price_limit(s, request.truncate_decimal));
        let (Some(block), Some(formula), Some((sign, limit))) =
            (block, union_formulas.get("CSR"), limit)
        else {
            return BTreeMap::new();
        };
        stamp_pricing::append_price_row(&mut problem, block, formula, sign, limit, m40, m40);
    }
    let priced_rows = problem.a_ub.len();
    for column in count..union.len() {
        let mut row = vec![0.0; problem.n];
        row[column] = 1.0;
        problem.a_ub.push(row);
        problem.b_ub.push(0.0);
    }
    let Ok((_, union_objective, duals, _)) = problem.solve_with_duals(&problem.c) else {
        return BTreeMap::new();
    };
    // 有意比 `accept_slack` 宽 10 倍: 这里比的不是"一个值离它的界多远", 而是两次独立
    // 求解的目标值对不对得上 —— 两边各带一份收敛残差, 目标值又是各列残差按成本系数
    // (千元级) 加权的和. 10 是经验取值, 没有实测表; 放宽的后果只是多认一次"对得上"
    // (配煤价值本就是参考值), 收紧的后果是配煤价值整张表缺失.
    if (union_objective - objective).abs() > 10.0 * accept_slack(objective, objective) {
        return BTreeMap::new();
    }
    union
        .iter()
        .enumerate()
        .map(|(column, coal)| {
            let rows: f64 = problem.a_ub[..priced_rows]
                .iter()
                .zip(&duals[1..])
                .map(|(row, dual)| row.get(column).copied().unwrap_or(0.0) * dual)
                .sum();
            (coal.name.clone(), -(duals[0] + rows))
        })
        .collect()
}

/// 配比 → 成本 / 订单 / 8 项体检. 求最优 ([`solve_once`]) 与验算 ([`evaluate_fixed`])
/// 共用这一段: 两条路必须算出同一套数, 各写一遍迟早漂移.
#[allow(clippy::too_many_arguments)]
fn assemble_result(
    coals: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    ratios: &[f64],
    // 占比大于它的煤才进配方与订单; 见 output_grain.
    grain: f64,
    penalty_by_indicator: &BTreeMap<String, f64>,
    warnings: Vec<String>,
) -> BlendResult {
    let penalty_per_ton: f64 = penalty_by_indicator.values().sum();

    let recipe = coals
        .iter()
        .zip(ratios)
        .filter(|(_, ratio)| **ratio > grain)
        .map(|(coal, ratio)| (coal.name.clone(), *ratio))
        .collect();
    let fob_per_ton: f64 = coals
        .iter()
        .zip(ratios)
        .map(|(coal, ratio)| coal.fob * ratio)
        .sum();
    let frt_per_ton: f64 = coals
        .iter()
        .zip(ratios)
        .map(|(coal, ratio)| coal.frt * ratio)
        .sum();
    let cif_per_ton = fob_per_ton + frt_per_ton;
    // 逐煤先算"修正价 − 报价"再加权, 而不是拿两个千元级总额相减.
    // 无采购条款时每一项恰是 0.0·x, 求和仍是精确 0; 相减形式数学上等价, 浮点上会留下
    // 1e-13 量级残差, 再乘以总吨数放大成一笔并不存在的买入修正.
    let purchase_adjust_per_ton: f64 = coals
        .iter()
        .zip(ratios)
        .map(|(coal, ratio)| (cif_eff_or_quoted(coal) - coal.cif()) * ratio)
        .sum();
    let cost = CostBreakdown {
        fob_per_ton,
        frt_per_ton,
        cif_per_ton,
        total_fob: request
            .total_quantity
            .map(|quantity| quantity * fob_per_ton),
        total_frt: request
            .total_quantity
            .map(|quantity| quantity * frt_per_ton),
        total_cif: request
            .total_quantity
            .map(|quantity| quantity * cif_per_ton),
        purchase_adjust_per_ton,
        penalty_per_ton,
        net_per_ton: cif_per_ton + purchase_adjust_per_ton + penalty_per_ton,
        total_purchase_adjust: request
            .total_quantity
            .map(|quantity| quantity * purchase_adjust_per_ton),
        total_penalty: request
            .total_quantity
            .map(|quantity| quantity * penalty_per_ton),
        total_net: request
            .total_quantity
            .map(|quantity| quantity * (cif_per_ton + purchase_adjust_per_ton + penalty_per_ton)),
    };
    let mut orders: Vec<OrderItem> = coals
        .iter()
        .zip(ratios)
        .filter(|(_, ratio)| **ratio > grain)
        .map(|(coal, ratio)| {
            let tons = request.total_quantity.map(|quantity| quantity * ratio);
            let effective = cif_eff_or_quoted(coal);
            OrderItem {
                coal: coal.name.clone(),
                ratio: *ratio,
                tons,
                fob_amount: tons.map(|value| value * coal.fob),
                frt_amount: tons.map(|value| value * coal.frt),
                cif_amount: tons.map(|value| value * coal.cif()),
                cif_eff_per_ton: effective,
                cif_eff_amount: tons.map(|value| value * effective),
                shovels: None,
            }
        })
        .collect();
    orders.sort_by(|left, right| right.ratio.total_cmp(&left.ratio));

    // 煤池公式要求全池每种煤都有该指标 (LP 行要逐列系数); 合同里不进 LP 的软/提示指标
    // 缺在没入选的煤上时, 改按实际入选的煤重建公式 —— 混合值只取决于配方里用到的煤.
    // 合同没提的指标照旧: 全池算不出就不展示.
    let used: Vec<(&Coal, f64)> = coals
        .iter()
        .zip(ratios)
        .filter(|(_, ratio)| **ratio > grain)
        .map(|(coal, ratio)| (*coal, *ratio))
        .collect();
    let used_coals: Vec<&Coal> = used.iter().map(|(coal, _)| *coal).collect();
    let used_sum: f64 = used.iter().map(|(_, ratio)| ratio).sum();
    let used_ratios: Vec<f64> = used.iter().map(|(_, ratio)| ratio / used_sum).collect();
    let used_formulas = if !formulas.contains_key("CSR")
        || specs
            .iter()
            .any(|spec| spec.indicator != "petro" && !formulas.contains_key(&spec.indicator))
    {
        build_formulas(&used_coals)
    } else {
        HashMap::new()
    };

    let mut indicator_check = Vec::new();
    for indicator in INDICATORS {
        let spec = specs
            .iter()
            .find(|spec| spec.indicator == indicator)
            .copied();
        let (evaluated, method, verified, proxy) = if indicator == "petro" {
            let value = reflectance::sigma(coals, ratios, grain);
            (
                value,
                EvaluationMethod::ReflectanceDistribution,
                false,
                value,
            )
        } else {
            let (formula, ratios) = match (formulas.get(indicator), spec) {
                (Some(formula), _) => (Some(formula), ratios),
                (None, Some(_)) => (used_formulas.get(indicator), used_ratios.as_slice()),
                (None, None) if indicator == "CSR" => {
                    (used_formulas.get(indicator), used_ratios.as_slice())
                }
                (None, None) => continue,
            };
            let value = formula.and_then(|f| f.evaluate(ratios));
            let proxy = formula.and_then(|f| {
                if f.method == EvaluationMethod::StampCharging {
                    value
                } else {
                    Some(f.proxy_value(ratios))
                }
            });
            (
                value,
                formula.map_or(EvaluationMethod::Unavailable, |f| f.method),
                formula.is_some_and(|f| f.verified),
                proxy,
            )
        };
        let Some(evaluated) = evaluated else {
            if spec.is_some() || method != EvaluationMethod::Unavailable {
                indicator_check.push(IndicatorCheck {
                    indicator: indicator.into(),
                    label_zh: label_zh(indicator).into(),
                    value: 0.0,
                    min: spec.and_then(|s| s.min),
                    max: spec.and_then(|s| s.max),
                    slack: None,
                    binding: false,
                    proxy_value: None,
                    evaluated_value: None,
                    judged_value: None,
                    uncertainty: None,
                    method: EvaluationMethod::Unavailable,
                    status: EvaluationStatus::Unverified,
                    model: None,
                    penalty_per_ton: None,
                });
            }
            continue;
        };
        let mut outcome = check_value(evaluated, spec, request.truncate_decimal, verified);
        // 计价指标超合同界是预期行为(已折算成扣款), 只要未越拒收线就不判 Fail.
        // 拒收线本身是 LP 硬约束; 验算走的是用户给的配比, 没有 LP 把关, 故这里显式复核.
        //
        // 与 LP 悬崖行是同一条线、同一条判定规则 (见 [`within_reject`]): 判定值越过
        // penalty.reject 才算越线, 放行量也与合同界共用 `check_value` 那一套 —— 否则
        // LP 认可的解会被判成 Fail, 经 finalize_quality_status 变成 NeedsReview, 正确配方
        // 被盖上"需要复核". 两边只差安全余量 margin: 它只收紧 LP, 体检按合同上的数字判.
        if let Some(spec) = spec {
            if spec.enforcement == Enforcement::Priced
                && outcome.status == EvaluationStatus::Fail
                && within_reject(spec, evaluated, request.truncate_decimal)
            {
                outcome.status = if indicator == "petro" {
                    EvaluationStatus::Unverified
                } else {
                    EvaluationStatus::TolerancePass
                };
            }
        }
        indicator_check.push(IndicatorCheck {
            indicator: indicator.into(),
            label_zh: label_zh(indicator).into(),
            value: evaluated,
            min: spec.and_then(|item| item.min),
            max: spec.and_then(|item| item.max),
            slack: outcome.slack,
            binding: outcome.binding,
            proxy_value: proxy,
            evaluated_value: Some(evaluated),
            judged_value: Some(outcome.judged),
            uncertainty: None,
            method,
            status: outcome.status,
            model: None,
            penalty_per_ton: penalty_by_indicator.get(indicator).copied(),
        });
    }

    let mut result = BlendResult {
        ok: true,
        reason: None,
        infeasible_bounds: Vec::new(),
        undetermined: false,
        recipe,
        cost: Some(cost),
        orders,
        indicator_check,
        warnings,
        quality_status: QualityStatus::Estimated,
        evaluation_iterations: 0,
        csr_stamp_estimate: None,
        rank_variance: None,
        csr_interaction_penalty: None,
        shovel_extra_cost: None,
        coal_values: Vec::new(),
        market_price: None,
        market_price_from_group: false,
        price_robustness: None,
        blend_values: BTreeMap::new(),
    };
    // 保留旧客户端读取的字段，与合同体检复用同一个数。
    if let Some(check) = result
        .indicator_check
        .iter()
        .find(|check| check.indicator == "CSR")
    {
        result.csr_stamp_estimate = check.evaluated_value;
        if check.evaluated_value.is_none()
            && (formulas.contains_key("CSR") || used_formulas.contains_key("CSR"))
        {
            result
                .warnings
                .push("捣固 CSR 超出公式适用范围，不能据此判定强度".into());
        }
    }
    if result
        .indicator_check
        .iter()
        .any(|c| c.method == EvaluationMethod::ReflectanceDistribution)
    {
        result
            .warnings
            .push("配煤反射率标准差按质量配比近似测点比例估算，最终以配煤样实测为准".into());
    }
    if let Some(spec) = specs.iter().find(|s| s.indicator == "petro") {
        if result
            .indicator_check
            .iter()
            .any(|c| c.indicator == "petro" && c.evaluated_value.is_none())
        {
            let missing: Vec<_> = used_coals
                .iter()
                .filter(|coal| reflectance::moments(coal).is_none())
                .map(|coal| coal.name.as_str())
                .collect();
            let pricing = if spec.enforcement == Enforcement::Priced {
                "；该项扣款待定，合计未包含"
            } else {
                ""
            };
            result.warnings.push(format!(
                "{} 缺同批次 Rran 或反射率标准差，配煤岩相待实测{}",
                missing.join("、"),
                pricing
            ));
        }
    }
    finalize_quality_status(&mut result, specs);
    result
}

/// 验算: 按用户给定的配比出成本与 8 项体检, 不求最优.
///
/// 与求最优共用 [`assemble_result`], 所以两条路对同一配比算出的是同一套数.
/// 差别只在: 配方是用户给的, 超标逐项标 Fail (整体 NeedsReview), 不回"不可行";
/// 计价指标的扣款按偏离量直接走档位表, 与 LP 档位列在最优点上相等.
fn evaluate_fixed(
    kept: &[&Coal],
    specs: &[&Spec],
    request: &BlendRequest,
    formulas: &HashMap<String, MetricFormula>,
    fixed: &BTreeMap<String, f64>,
    mut warnings: Vec<String>,
) -> BlendResult {
    for (name, share) in fixed {
        if !share.is_finite() || *share < 0.0 {
            let reason = format!("验算配比无效: {name} 的份数 {share} 须为非负数");
            return BlendResult::infeasible(&reason, warnings);
        }
        if *share <= 0.0 {
            continue;
        }
        if !request.coals.iter().any(|coal| &coal.name == name) {
            let reason = format!("验算配比里的 {name} 不在煤池中");
            return BlendResult::infeasible(&reason, warnings);
        }
        // 缺合同要求指标 / 越采购拒收线的煤已被剔出; 用户给了份数就不能悄悄按 0 算.
        if !kept.iter().any(|coal| &coal.name == name) {
            let reason = format!("{name} 已被剔出煤池 (原因见警告), 不能按给定配比验算");
            return BlendResult::infeasible(&reason, warnings);
        }
    }
    let share_of = |coal: &&Coal| fixed.get(&coal.name).copied().unwrap_or(0.0);
    let total: f64 = kept.iter().map(share_of).sum();
    if total <= 0.0 {
        return BlendResult::infeasible("验算配比的份数合计须大于 0", warnings);
    }
    // 每份有限、合计却溢出成 inf 时, 归一化会把配比全变成 0, 结果是空配方、成本 0.
    if !total.is_finite() {
        return BlendResult::infeasible(
            "验算配比的份数合计过大 (溢出), 请按比例缩小份数",
            warnings,
        );
    }
    let ratios: Vec<f64> = kept.iter().map(|coal| share_of(coal) / total).collect();
    // 验算不求最优, 不会去满足配比下限; 给定配比够不到时如实告警, 配比照算.
    let mut floors: Vec<(&String, &f64)> = request
        .min_ratios
        .iter()
        .filter(|(_, floor)| **floor > 0.0)
        .collect();
    floors.sort_by(|left, right| left.0.cmp(right.0));
    for (name, floor) in floors {
        let ratio = kept
            .iter()
            .zip(&ratios)
            .find(|(coal, _)| &coal.name == name)
            .map_or(0.0, |(_, ratio)| *ratio);
        if ratio + MIN_RATIO_TOLERANCE < *floor {
            warnings.push(format!(
                "验算配比里 {name} 占 {:.2}%, 低于配比下限 {:.2}%",
                ratio * 100.0,
                floor * 100.0
            ));
        }
    }

    let mut penalty_by_indicator = BTreeMap::new();
    for spec in specs
        .iter()
        .filter(|spec| spec.enforcement == Enforcement::Priced)
    {
        if spec.indicator == "petro" {
            if let Some(value) = reflectance::sigma(kept, &ratios, 0.0) {
                penalty_by_indicator
                    .insert("petro".into(), reflectance::penalty(spec, value, request));
            }
            continue;
        }
        let (Some(formula), Some(penalty)) = (formulas.get(&spec.indicator), &spec.penalty) else {
            continue;
        };
        let Some(value) = formula.evaluate(&ratios) else {
            continue;
        };
        // 超出合同界的量 —— 与 append_priced_blocks 吸收行的合同界是同一条线.
        let rule = acceptance_rule(spec, request.truncate_decimal);
        let deviation = match spec.direction {
            Direction::Upper => spec.max.map(|max| value - executed_upper(max, &rule, 0.0)),
            Direction::Lower => spec.min.map(|min| executed_lower(min, &rule, 0.0) - value),
            Direction::Range => None,
        };
        if let Some(deviation) = deviation {
            penalty_by_indicator.insert(
                spec.indicator.clone(),
                tiered_amount(&penalty.tiers, deviation),
            );
        }
    }

    assemble_result(
        kept,
        specs,
        request,
        formulas,
        &ratios,
        0.0,
        &penalty_by_indicator,
        warnings,
    )
}

fn finalize_quality_status(result: &mut BlendResult, specs: &[&Spec]) {
    if !result.ok {
        result.quality_status = QualityStatus::NeedsReview;
        return;
    }
    let mut estimated = specs.is_empty();
    let mut evaluated_contract_items = 0usize;
    for spec in specs {
        if spec.enforcement == Enforcement::Advisory {
            continue;
        }
        evaluated_contract_items += 1;
        let Some(check) = result
            .indicator_check
            .iter()
            .find(|check| check.indicator == spec.indicator)
        else {
            result.quality_status = QualityStatus::NeedsReview;
            return;
        };
        if check.evaluated_value.is_none()
            && matches!(spec.enforcement, Enforcement::Hard | Enforcement::Priced)
        {
            result.quality_status = QualityStatus::NeedsReview;
            return;
        }
        match check.status {
            EvaluationStatus::Fail => {
                result.quality_status = QualityStatus::NeedsReview;
                return;
            }
            EvaluationStatus::Unverified => estimated = true,
            EvaluationStatus::Pass | EvaluationStatus::TolerancePass => {}
        }
    }
    if evaluated_contract_items == 0 {
        result.quality_status = QualityStatus::Estimated;
        return;
    }
    result.quality_status = if estimated {
        QualityStatus::Estimated
    } else {
        QualityStatus::Verified
    };
}

// ============================================================================
// Clarabel LP 子问题
// ============================================================================

#[derive(Clone)]
struct LpProblem {
    /// 参与 Σx=1 的前若干列 (配比变量).
    ratio_count: usize,
    /// 总列数 = ratio_count + 档位变量数.
    n: usize,
    c: Vec<f64>,
    a_ub: Vec<Vec<f64>>,
    b_ub: Vec<f64>,
}

impl LpProblem {
    /// 返回的布尔标记解是否来自收紧重解 —— 那条路的解要按输出配方再过一道
    /// (`output_grain` 取 `None` 时不算解出), 正常路径不加.
    fn solve(&self) -> Result<(Vec<f64>, f64, bool), LpFailure> {
        self.solve_with_duals(&self.c)
            .map(|(solution, objective, _, tightened)| (solution, objective, tightened))
    }

    /// 把某个指标推到极值 (Upper 求最小, Lower 求最大), 返回该指标的评估值.
    ///
    /// 只换目标向量, 约束原样复用. 目标只写配比列: 分母恒为 1 且 Σx=1
    /// (由 `test_all_formulas_have_unit_denominators` 钉住)，捣固 CSR 在受限 M40 区间单调递增，
    /// 因此使用线性量作目标能取得相同的极值配比。
    fn optimize_indicator(&self, formula: &MetricFormula, direction: Direction) -> Option<f64> {
        let sign = match direction {
            Direction::Upper => 1.0,
            Direction::Lower => -1.0,
            Direction::Range => return None,
        };
        let mut objective = vec![0.0; self.n];
        for (column, coefficient) in formula.numerators.iter().take(self.ratio_count).enumerate() {
            objective[column] = sign * coefficient;
        }
        let (solution, _) = self.solve_with(&objective).ok()?;
        formula.evaluate(&solution[..self.ratio_count])
    }

    /// 同一组约束换一个目标向量求解. 行不复制, 诊断的每次探测都走这里.
    fn solve_with(&self, c: &[f64]) -> Result<(Vec<f64>, f64), LpFailure> {
        self.solve_with_duals(c)
            .map(|(solution, objective, _, _)| (solution, objective))
    }

    /// 同 [`Self::solve_with`], 另带回 Clarabel 对偶变量 z (行序: Σx=1, a_ub 各行, x≥0 各行).
    /// Clarabel 的 KKT 为 c + Aᵀz = 0, 故列 j 的检验数 = c_j + z₀ + Σ a_rj·z_r.
    /// 返回的布尔标记解是否来自收紧重解.
    ///
    /// 求解器报"解出来了"而解过不了 [`Self::accept`] 时, 按 [`POSTCHECK_TIGHTEN_STEPS`]
    /// 把复核没过的行的界往里收一丝重解, 复核仍按原始界做. 夹 0 + 归一化会把顶格行的
    /// 残差放大几倍 (实测 2.9e-8 → 1.27e-7, 越过放行量 1.19e-7), 直接丢解会把严格可行的
    /// 合同报成"约束冲突". 只收复核没过的行: 每种煤系数都正好等于界的行恒成立
    /// (等价于 `Σ0·x ≤ 0`), 收一丝就变恒不成立, 整份可行的合同会被拖死 —— 同一规格的煤可能在
    /// 某一指标上全都等于合同界. 收紧只在这条失败路上发生, 一次就过复核的正常求解
    /// 结果不变.
    fn solve_with_duals(&self, c: &[f64]) -> Result<(Vec<f64>, f64, Vec<f64>, bool), LpFailure> {
        debug_assert!(
            self.ratio_count <= self.n
                && c.len() == self.n
                && self.a_ub.len() == self.b_ub.len()
                && self.a_ub.iter().all(|row| row.len() <= self.n),
            "LpProblem 宽度不一致: ratio_count={}, n={}, c={}",
            self.ratio_count,
            self.n,
            c.len()
        );
        let (solution, duals) = self.run_clarabel(c, &self.b_ub)?;
        let mut failed_rows = match self.accept(c, solution, duals) {
            Ok((solution, objective, duals)) => return Ok((solution, objective, duals, false)),
            Err(failed) => failed,
        };
        for step in POSTCHECK_TIGHTEN_STEPS {
            // 空 = 结构性失败 (解非有限/为负/配比和不对), 收紧同一组界不会有变化.
            if failed_rows.is_empty() {
                break;
            }
            let tightened: Vec<f64> = self
                .a_ub
                .iter()
                .zip(&self.b_ub)
                .enumerate()
                .map(|(index, (row, bound))| {
                    if !failed_rows.contains(&index) {
                        return *bound;
                    }
                    let scale = row
                        .iter()
                        .fold(bound.abs(), |largest, value| largest.max(value.abs()));
                    bound - step * (1.0 + scale)
                })
                .collect();
            // 收紧后不可行/不收敛: 可行域比这一丝还薄, 再收只会更糟.
            let Ok((solution, duals)) = self.run_clarabel(c, &tightened) else {
                break;
            };
            match self.accept(c, solution, duals) {
                Ok((solution, objective, duals)) => return Ok((solution, objective, duals, true)),
                Err(now_failed) => {
                    // 下一级把新没过复核的行一并收上.
                    for index in now_failed {
                        if !failed_rows.contains(&index) {
                            failed_rows.push(index);
                        }
                    }
                }
            }
        }
        Err(LpFailure::Numerical("解未通过约束复核".into()))
    }

    /// 以给定右端项跑一次 Clarabel, 只按求解器状态分类, 不做解后复核.
    fn run_clarabel(&self, c: &[f64], b_ub: &[f64]) -> Result<(Vec<f64>, Vec<f64>), LpFailure> {
        let n = self.n;
        let inequality_count = self.a_ub.len();
        let total_rows = 1 + inequality_count + n;
        let mut triplets = Vec::new();

        for column in 0..self.ratio_count {
            triplets.push((0, column, 1.0));
        }
        for (row_index, row) in self.a_ub.iter().enumerate() {
            for (column, value) in row.iter().enumerate() {
                triplets.push((1 + row_index, column, *value));
            }
        }
        for column in 0..n {
            triplets.push((1 + inequality_count + column, column, -1.0));
        }

        let constraint_matrix = build_csc(total_rows, n, &triplets);
        let mut right_hand_side = vec![1.0];
        right_hand_side.extend_from_slice(b_ub);
        right_hand_side.extend(std::iter::repeat_n(0.0, n));
        let quadratic = CscMatrix::<f64>::zeros((n, n));
        let cones = [ZeroConeT(1), NonnegativeConeT(inequality_count + n)];
        let settings = DefaultSettingsBuilder::<f64>::default()
            .verbose(false)
            .max_iter(200)
            .build()
            .map_err(|_| LpFailure::Numerical("求解器参数无效".into()))?;
        let mut solver = DefaultSolver::new(
            &quadratic,
            c,
            &constraint_matrix,
            &right_hand_side,
            &cones,
            settings,
        );
        solver.solve();
        classify_status(solver.solution.status)?;
        Ok((solver.solution.x.clone(), solver.solution.z.clone()))
    }

    /// 解后复核: 夹 0、归一化配比列, 再逐行按原始界验.
    /// Ok = 通过; Err = 没过复核的行号 (空 = 结构性失败: 解非有限/为负/配比和不对,
    /// 不是某一行差一丝, 收紧重解帮不上忙).
    fn accept(
        &self,
        c: &[f64],
        mut solution: Vec<f64>,
        duals: Vec<f64>,
    ) -> Result<(Vec<f64>, f64, Vec<f64>), Vec<usize>> {
        let raw_sum: f64 = solution[..self.ratio_count].iter().sum();
        // 非负性同样受档位列不归一化之累: 最优解 d=0 时内点法从下方逼近, 会落在
        // -1e-8 量级. 下面立刻 max(0.0) 夹回, 故放宽到 FEASIBILITY_TOLERANCE 是安全的;
        // 它仍比 OUTPUT_RATIO_TOLERANCE(1e-5) 严两个数量级. raw_sum 保持 SOLUTION_TOLERANCE.
        let raw_valid = solution
            .iter()
            .all(|value| value.is_finite() && *value >= -FEASIBILITY_TOLERANCE)
            && (raw_sum - 1.0).abs() <= SOLUTION_TOLERANCE;
        if !raw_valid {
            return Err(Vec::new());
        }
        for value in &mut solution {
            *value = value.max(0.0);
        }
        let normalized_sum: f64 = solution[..self.ratio_count].iter().sum();
        if !normalized_sum.is_finite() || normalized_sum <= 0.0 {
            return Err(Vec::new());
        }
        for value in &mut solution[..self.ratio_count] {
            *value /= normalized_sum;
        }
        let failed: Vec<usize> = self
            .a_ub
            .iter()
            .zip(&self.b_ub)
            .enumerate()
            .filter_map(|(index, (row, bound))| {
                let activity: f64 = row
                    .iter()
                    .zip(&solution)
                    .map(|(coefficient, value)| coefficient * value)
                    .sum();
                // 相对判据: 配比列经归一化重投影后残差塌到 ~1e-13, 但档位列不归一化,
                // 残差保持在 Clarabel 的原始收敛量级; 而吸收行在每个计价最优解处按构造都是紧的.
                // 绝对容限会因此否掉正确解 —— 容限必须随行与解的量级缩放.
                // 公式与解后复核同一个 (`accept_slack`), 量级口径是 LP 行自己的:
                // `Σ|aᵢxᵢ|` 与 `|界|` 里大的那个 (见 `FEASIBILITY_TOLERANCE` 的说明).
                let row_magnitude: f64 = row
                    .iter()
                    .zip(&solution)
                    .map(|(coefficient, value)| (coefficient * value).abs())
                    .sum();
                (activity > bound + accept_slack(row_magnitude, *bound)).then_some(index)
            })
            .collect();
        let objective = c
            .iter()
            .zip(&solution)
            .map(|(coefficient, value)| coefficient * value)
            .sum();
        if failed.is_empty() {
            Ok((solution, objective, duals))
        } else {
            Err(failed)
        }
    }
}

/// Clarabel 状态 → 能用 / 证实不可行 / 数值上没算出结论.
fn classify_status(status: SolverStatus) -> Result<(), LpFailure> {
    match status {
        SolverStatus::Solved | SolverStatus::AlmostSolved => Ok(()),
        SolverStatus::PrimalInfeasible | SolverStatus::AlmostPrimalInfeasible => {
            Err(LpFailure::Infeasible)
        }
        other => Err(LpFailure::Numerical(status_zh(other).into())),
    }
}

/// 求解器状态的中文说法. reason 是面向用户的文字, 不拼英文枚举名.
fn status_zh(status: SolverStatus) -> &'static str {
    match status {
        SolverStatus::MaxIterations => "迭代次数用尽",
        SolverStatus::MaxTime => "求解超时",
        SolverStatus::NumericalError => "数值错误",
        SolverStatus::InsufficientProgress => "迭代停滞",
        _ => "求解器状态异常",
    }
}

/// 求解失败时的 reason: 逐项诊断给出真凶 (子问题最优值确实越过执行界) ⇒ 原问题必无
/// 可行解, 合同与煤池确实冲突 —— 与求解器这次是没收敛还是别的原因无关, 报"约束冲突".
/// 诊断也落空时才按求解器的状态如实说"没算出可靠结论".
fn failure_reason(failure: &LpFailure, diagnosis: &[InfeasibleBound]) -> String {
    if diagnosis.is_empty() {
        failure.reason()
    } else {
        CONFLICT_REASON.into()
    }
}

fn build_csc(rows: usize, columns: usize, triplets: &[(usize, usize, f64)]) -> CscMatrix<f64> {
    let mut by_column: Vec<Vec<(usize, f64)>> = vec![Vec::new(); columns];
    for &(row, column, value) in triplets {
        by_column[column].push((row, value));
    }
    let mut column_pointers = Vec::with_capacity(columns + 1);
    let mut row_values = Vec::new();
    let mut nonzero_values = Vec::new();
    column_pointers.push(0);
    for column in &mut by_column {
        column.sort_by_key(|&(row, _)| row);
        for &(row, value) in column.iter() {
            row_values.push(row);
            nonzero_values.push(value);
        }
        column_pointers.push(row_values.len());
    }
    CscMatrix::new(rows, columns, column_pointers, row_values, nonzero_values)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 计价约束行的线性性依赖 den·x = Σx = 1.
    /// 若引入非单位分母的 MetricFormula, 罚项行会静默失真 —— 用这条测试钉住.
    #[test]
    fn test_all_formulas_have_unit_denominators() {
        let coals = [
            crate::coal_from_tuple(
                "甲",
                (1.0, 9.0, 24.0, 88.0, 16.0, 0.10, 65.0, 8.0, 1000.0, 0.0),
            ),
            crate::coal_from_tuple(
                "乙",
                (0.8, 8.0, 26.0, 90.0, 18.0, 0.10, 66.0, 8.0, 1100.0, 0.0),
            ),
        ];
        let refs: Vec<&Coal> = coals.iter().collect();

        let check = |label: &str, formulas: &HashMap<String, MetricFormula>| {
            assert!(!formulas.is_empty(), "{label}: 应至少构造出一个公式");
            for (indicator, formula) in formulas {
                assert_eq!(
                    formula.denominators.len(),
                    refs.len(),
                    "{label}: {indicator} 的分母长度应与煤数一致"
                );
                assert!(
                    formula
                        .denominators
                        .iter()
                        .all(|value| (value - 1.0).abs() < 1e-12),
                    "{label}: {indicator} 的分母非单位, 计价约束将失真"
                );
            }
        };

        check("线性公式", &build_formulas(&refs));
    }

    /// 求解器状态分三类: 只有证实不可行才是"约束冲突", 迭代用尽/数值错误要如实说没算出结论.
    #[test]
    fn test_solver_status_classification() {
        assert_eq!(classify_status(SolverStatus::Solved), Ok(()));
        assert_eq!(classify_status(SolverStatus::AlmostSolved), Ok(()));
        for status in [
            SolverStatus::PrimalInfeasible,
            SolverStatus::AlmostPrimalInfeasible,
        ] {
            assert_eq!(classify_status(status), Err(LpFailure::Infeasible));
            assert_eq!(LpFailure::Infeasible.reason(), "约束冲突, LP 不可行");
        }
        for status in [
            SolverStatus::MaxIterations,
            SolverStatus::InsufficientProgress,
            SolverStatus::NumericalError,
            SolverStatus::MaxTime,
        ] {
            let failure = classify_status(status).expect_err("不该当作解出");
            assert!(matches!(failure, LpFailure::Numerical(_)), "{failure:?}");
            let reason = failure.reason();
            assert!(!reason.contains("约束冲突"), "{reason}");
            assert!(reason.contains("无法判定"), "{reason}");
            // 面向用户的文字用中文, 不拼英文枚举名.
            assert!(!reason.contains(&format!("{status:?}")), "{reason}");
        }
    }

    /// reason 的选择: 逐项诊断给出真凶 ⇒ 合同确实不可行已被证明, 无论求解器是没收敛
    /// 还是别的原因都报"约束冲突"; 诊断落空时才按求解器状态说"无法判定".
    #[test]
    fn test_failure_reason_prefers_proven_conflict() {
        let culprit = InfeasibleBound {
            indicator: "V".into(),
            label_zh: "挥发".into(),
            direction: Direction::Upper,
            required: 21.92,
            enforced: 21.99999,
            margin: 0.0,
            achievable: 22.0,
            relax_to: Some(22.0),
        };
        let numerical = LpFailure::Numerical("迭代停滞".into());
        assert_eq!(
            failure_reason(&numerical, std::slice::from_ref(&culprit)),
            CONFLICT_REASON
        );
        let undetermined = failure_reason(&numerical, &[]);
        assert!(undetermined.contains("无法判定"), "{undetermined}");
        assert!(undetermined.contains("迭代停滞"), "{undetermined}");
        assert_eq!(failure_reason(&LpFailure::Infeasible, &[]), CONFLICT_REASON);
        // LP 有解但解后复核没过: 诊断找到真凶时仍报冲突, 落空时如实说没算出结论.
        let post_check = LpFailure::PostCheck(vec!["粘结".into()]);
        assert_eq!(
            failure_reason(&post_check, std::slice::from_ref(&culprit)),
            CONFLICT_REASON
        );
        let undetermined = failure_reason(&post_check, &[]);
        assert!(undetermined.contains("解后复核"), "{undetermined}");
        assert!(undetermined.contains("粘结"), "{undetermined}");
        assert!(undetermined.contains("无法判定"), "{undetermined}");
        assert!(!undetermined.contains("约束冲突"), "{undetermined}");
    }

    /// 档位列不得参与 Σx=1.
    ///
    /// 本测试中附加列最优解为 0, 归一化是否误缩放它不可观测——
    /// 归一化只对配比列生效由 [`test_lp_problem_handles_nonzero_extra_column`] 覆盖.
    #[test]
    fn test_lp_problem_excludes_extra_columns_from_sum() {
        let problem = LpProblem {
            ratio_count: 2,
            n: 3,
            c: vec![10.0, 20.0, 5.0],
            a_ub: Vec::new(),
            b_ub: Vec::new(),
        };
        let (solution, objective, _) = problem.solve().expect("应可解");
        assert_eq!(solution.len(), 3, "解应含全部列");
        assert!(
            (solution[0] + solution[1] - 1.0).abs() < 1e-6,
            "前 ratio_count 列之和应为 1, 实得 {}",
            solution[0] + solution[1]
        );
        assert!(solution[0] > 0.999, "应全选更便宜的第 0 列");
        assert!(solution[2].abs() < 1e-6, "附加列成本为正, 最优应取 0");
        assert!(
            (objective - 10.0).abs() < 1e-4,
            "目标值应为 10, 实得 {objective}"
        );
    }

    /// 附加列在最优解处非零时, 三处改动(等式行/raw_sum/归一化)才全部可检验——
    /// 本测试是"归一化只对配比列生效"这一断言唯一能证伪的用例.
    ///
    /// 约束 x0 + x1 − d ≤ 0.5 (d 即附加列 solution[2]), 因 Σx = 1 故等价于强制 d ≥ 0.5.
    /// 若 raw_sum 仍对全部列求和: 1 + 0.5 = 1.5 ≠ 1 ⇒ 可行性校验失败 ⇒ solve 返回 Err ⇒ 本测试 panic.
    /// 若归一化仍对全部列做: 配比被 1.5 除 ⇒ 前两列之和变成 0.667 ⇒ 断言失败.
    #[test]
    fn test_lp_problem_handles_nonzero_extra_column() {
        let problem = LpProblem {
            ratio_count: 2,
            n: 3,
            c: vec![10.0, 20.0, 5.0],
            a_ub: vec![vec![1.0, 1.0, -1.0]],
            b_ub: vec![0.5],
        };
        let (solution, objective, _) = problem.solve().expect("应可解");
        assert!(
            (solution[0] + solution[1] - 1.0).abs() < 1e-6,
            "配比列之和应为 1, 实得 {}",
            solution[0] + solution[1]
        );
        assert!(
            (solution[2] - 0.5).abs() < 1e-5,
            "附加列应被约束逼到 0.5, 实得 {}",
            solution[2]
        );
        // 10·1 + 20·0 + 5·0.5 = 12.5
        assert!(
            (objective - 12.5).abs() < 1e-4,
            "目标值应为 12.5, 实得 {objective}"
        );
    }

    // ========================================================================
    // 不可行诊断
    // ========================================================================

    /// 只带化验六项的煤 (无 petro/CSR), 与用户实际录入的化验单一致.
    fn assay_coal(name: &str, assay: (f64, f64, f64, f64, f64, f64), fob: f64) -> Coal {
        let (s, a, v, g, y, m) = assay;
        Coal {
            name: name.into(),
            props: [("S", s), ("A", a), ("V", v), ("G", g), ("Y", y), ("M", m)]
                .into_iter()
                .map(|(indicator, value)| (indicator.to_string(), value))
                .collect(),
            fob,
            frt: 0.0,
            purchase_terms: None,
            coal_type: None,
            form: None,
            region: None,
            province: None,
            city: None,
            county: None,
        }
    }

    /// 用户线上撞到不可行的那个煤池.
    pub(super) fn real_case_coals() -> Vec<Coal> {
        vec![
            assay_coal("兴无", (2.1, 8.5, 18.0, 70.0, 18.0, 12.0), 2400.0),
            assay_coal("第三", (0.73, 12.14, 34.0, 85.0, 15.0, 12.0), 1550.0),
            assay_coal("第二", (0.78, 11.5, 23.0, 86.0, 15.0, 12.0), 2125.0),
            assay_coal("第一", (1.0, 13.85, 21.0, 85.0, 15.0, 12.0), 2465.0),
        ]
    }

    fn request_of(coals: Vec<Coal>, specs: Vec<Spec>) -> BlendRequest {
        BlendRequest {
            coals,
            specs,
            total_quantity: Some(3_700.0),
            truncate_decimal: true,
            fixed_ratios: None,
            rank_interaction: None,
            price_factor: None,
            price_robustness: None,
            shovel_tons: None,
            min_ratios: Default::default(),
        }
    }

    /// 用户线上那一单: 灰 ≤10 在这个煤池里根本做不到, 而报错只说"约束冲突".
    ///
    /// 五条约束同时在场是这条测试的关键 —— 只有一条时"指认真凶"和"把在场的都报一遍"
    /// 看不出区别.
    #[test]
    fn test_infeasible_diagnosis_names_ash_with_a_number() {
        let result = solve(&request_of(
            real_case_coals(),
            vec![
                Spec::upper("A", 10.0),
                Spec::upper("S", 1.0),
                Spec::upper("V", 28.0),
                Spec::lower("Y", 15.0),
                Spec::lower("G", 85.0),
            ],
        ));

        assert!(!result.ok, "这份合同在这个煤池里应当不可行");
        let named: Vec<&str> = result
            .infeasible_bounds
            .iter()
            .map(|bound| bound.indicator.as_str())
            .collect();
        assert_eq!(
            named,
            ["A"],
            "只有单独放宽灰分才能救活这一单, 其余四项不该被指认"
        );

        let ash = &result.infeasible_bounds[0];
        assert_eq!(ash.label_zh, "灰");
        assert_eq!(ash.direction, Direction::Upper);
        assert_eq!(ash.required, 10.0, "要展示合同界, 不是 LP 折算后的界");
        // 手算: G≥85 把兴无 (G=70) 压到 1/16 以内, 而兴无是唯一灰分低于 10 的煤,
        // 余量只能给灰分最低的第二 (11.5): 8.5×1/16 + 11.5×15/16 = 11.3125.
        assert!(
            (ash.achievable - 11.3125).abs() < 0.01,
            "灰分最低只能到 11.31, 实得 {}",
            ash.achievable
        );
    }

    /// 计价指标的硬界是拒收线, 不是合同界 —— 超合同界只是扣款, 越拒收线才不可行.
    /// 这里合同上限 9 与拒收线 10 刻意分开: 拿错哪个当"合同要求"都会被这条测出来.
    #[test]
    fn test_priced_diagnosis_reports_the_reject_line() {
        let mut ash = Spec::upper("A", 9.0);
        ash.enforcement = Enforcement::Priced;
        ash.penalty = Some(Penalty {
            tiers: vec![
                PenaltyTier {
                    width: Some(0.5),
                    rate: 10.0,
                },
                PenaltyTier {
                    width: None,
                    rate: 50.0,
                },
            ],
            reject: 10.0,
        });
        // 关掉截断判定, 让手算的界就是 LP 的界.
        let result = solve(&BlendRequest {
            coals: real_case_coals(),
            specs: vec![ash, Spec::lower("G", 85.0)],
            total_quantity: Some(3_700.0),
            truncate_decimal: false,
            fixed_ratios: None,
            rank_interaction: None,
            price_factor: None,
            price_robustness: None,
            shovel_tons: None,
            min_ratios: Default::default(),
        });

        assert!(!result.ok, "灰分连拒收线 10 都够不到, 应当不可行");
        let ash_bound = result
            .infeasible_bounds
            .iter()
            .find(|bound| bound.indicator == "A")
            .expect("应指认灰分");
        assert_eq!(
            ash_bound.required, 10.0,
            "计价项要展示拒收线 10, 不是合同上限 9"
        );
        assert!(
            (ash_bound.achievable - 11.3125).abs() < 0.01,
            "灰分最低仍是 11.31, 实得 {}",
            ash_bound.achievable
        );

        // 粘结这一侧同样是真凶: 少了硫/挥发/胶质的牵制, 单独把 G 放到 78 也能可行.
        // 手算: 灰 ≤10 要兴无占一半 (11.5−3x≤10 ⇒ x≥0.5), 粘结随之被压到 86−16×0.5=78.
        let g_bound = result
            .infeasible_bounds
            .iter()
            .find(|bound| bound.indicator == "G")
            .expect("粘结单独放宽也能救活, 应一并指认");
        assert_eq!(g_bound.direction, Direction::Lower);
        assert_eq!(g_bound.required, 85.0);
        assert!(
            (g_bound.achievable - 78.0).abs() < 0.01,
            "粘结最高只能到 78, 实得 {}",
            g_bound.achievable
        );
        assert_eq!(result.infeasible_bounds.len(), 2, "只有这两项能单独放宽");
    }

    /// 区间约束上下两侧都可能是真凶, 诊断必须说清是哪一侧.
    /// 这里挥发下限 10 轻松满足, 够不到的只有上限 15.
    #[test]
    fn test_range_diagnosis_picks_the_violated_side() {
        let result = solve(&request_of(
            real_case_coals(),
            vec![Spec::range("V", 10.0, 15.0)],
        ));

        assert!(!result.ok, "全煤池挥发都在 18 以上, 上限 15 做不到");
        assert_eq!(
            result.infeasible_bounds.len(),
            1,
            "只有上限够不到, 下限一侧不该也报一条: {:?}",
            result.infeasible_bounds
        );
        let bound = &result.infeasible_bounds[0];
        assert_eq!(bound.indicator, "V");
        assert_eq!(bound.direction, Direction::Upper);
        assert_eq!(bound.required, 15.0);
        // 兴无挥发 18 最低, 其余都更高.
        assert!(
            (bound.achievable - 18.0).abs() < 0.01,
            "挥发最低只能到 18, 实得 {}",
            bound.achievable
        );
    }

    /// 三条约束两两都冲突时, 放宽任何单独一项都救不回来 —— 此时要如实交白卷,
    /// 而不是随便指一个煤池里最紧的指标当真凶.
    #[test]
    fn test_diagnosis_stays_empty_when_no_single_spec_explains() {
        // 每种煤只在一项上过关, 另两项都远超界: 任意两条约束同时在场就已经不可行.
        let coals = vec![
            assay_coal("硫优", (1.0, 20.0, 40.0, 85.0, 15.0, 12.0), 1000.0),
            assay_coal("灰优", (10.0, 2.0, 40.0, 85.0, 15.0, 12.0), 1000.0),
            assay_coal("挥优", (10.0, 20.0, 4.0, 85.0, 15.0, 12.0), 1000.0),
        ];
        let result = solve(&request_of(
            coals,
            vec![
                Spec::upper("S", 2.0),
                Spec::upper("A", 4.0),
                Spec::upper("V", 8.0),
            ],
        ));

        assert!(!result.ok, "三项两两冲突, 应当不可行");
        assert_eq!(result.reason.as_deref(), Some("约束冲突, LP 不可行"));
        assert!(
            result.infeasible_bounds.is_empty(),
            "没有哪一项单独放宽能可行, 不该指认任何一项: {:?}",
            result.infeasible_bounds
        );
    }

    /// 有安全余量时, 合同界与真正卡住这一单的执行界不是同一条线, 两条都要报.
    ///
    /// 合同 灰 ≤9、余量 1.0 ⇒ LP 按 ≤8 执行; 煤池最低只能做到 9.0.
    /// 只报合同界的话界面会是"要求 ≤9, 最好能做到 9" —— 看着已经达标却被指认为元凶,
    /// 而且"把合同放宽到 9 就能可行"是假的: 真正要让开的是 8 那条线.
    #[test]
    fn test_margin_reports_both_contract_and_enforced_bound() {
        let mut ash = Spec::upper("A", 9.0);
        ash.margin = Some(1.0);
        let request = BlendRequest {
            coals: vec![
                assay_coal("低灰", (0.8, 9.0, 24.0, 88.0, 16.0, 10.0), 1000.0),
                assay_coal("高灰", (0.8, 12.0, 24.0, 88.0, 16.0, 10.0), 900.0),
            ],
            specs: vec![ash],
            total_quantity: None,
            truncate_decimal: false,
            fixed_ratios: None,
            rank_interaction: None,
            price_factor: None,
            price_robustness: None,
            shovel_tons: None,
            min_ratios: Default::default(),
        };
        let result = solve(&request);

        assert!(!result.ok, "煤池最低 9.0, 够不到收紧后的 8.0");
        assert_eq!(result.infeasible_bounds.len(), 1);
        let bound = &result.infeasible_bounds[0];
        assert_eq!(bound.required, 9.0, "合同界是用户在合同上认得的那个数");
        assert_eq!(bound.enforced, 8.0, "执行界 = 合同界 9 扣掉安全余量 1");
        assert!(
            (bound.achievable - 9.0).abs() < 0.01,
            "最低只能到 9.0, 实得 {}",
            bound.achievable
        );
    }

    /// 按诊断给的"放宽到"改合同, 再解一次.
    ///
    /// 反解放宽目标的本意: 逐档真解, 全都试不通就给 None —— 不拿没试过的数充数.
    ///
    /// 灰 ≤8 与粘结 ≥99 在这个煤池里各自都够不到 (灰最低 8.5, 粘结最高 86)。只放宽灰分,
    /// 粘结仍然挡着, 哪一档都解不出, 所以说不出灰分该填几。对照: 只有灰分一项时, 同样的
    /// 反解给得出数, 而且照着改真能解出。
    #[test]
    fn test_relax_target_is_none_when_another_spec_still_blocks() {
        let ash = Spec::upper("A", 8.0);
        let lowest_ash = 8.5;

        let blocked = request_of(real_case_coals(), vec![ash.clone(), Spec::lower("G", 99.0)]);
        assert_eq!(
            relax_target(&ash, &blocked, Direction::Upper, lowest_ash),
            None,
            "粘结还挡着, 灰分放宽到多少都解不出, 不该给数"
        );

        let alone = request_of(real_case_coals(), vec![ash.clone()]);
        let relax_to = relax_target(&ash, &alone, Direction::Upper, lowest_ash)
            .expect("只有灰分一项时应试得出可填的数");
        assert!(
            (relax_to - lowest_ash).abs() < 1e-9,
            "应给灰分最低能做到的 8.5, 实得 {relax_to}"
        );
        let relaxed = request_of(real_case_coals(), vec![Spec::upper("A", relax_to)]);
        assert!(solve(&relaxed).ok, "改成 {relax_to} 之后必须真的解得出配方");
    }

    /// relax_to 宣称的是"合同上这个数改成它就能求出配方" —— 唯一说得过去的验收就是
    /// 真改真解. 前两版分别用"差 achievable−合同界"和"差 achievable−执行界"推,
    /// 都没有真解一遍, 于是两种推法各自的反例都溜了过去.
    /// 复用生产代码的 request_with_bound: 测试改合同的方式必须和实现改的是同一处,
    /// 否则验的就不是同一件事.
    fn resolve_after_relaxing(
        request: &BlendRequest,
        bound: &InfeasibleBound,
        relax_to: f64,
    ) -> BlendResult {
        let spec = request
            .specs
            .iter()
            .find(|spec| spec.indicator == bound.indicator)
            .expect("诊断指认的指标应能在请求里找到")
            .clone();
        solve(&request_with_bound(
            request,
            &spec,
            bound.direction,
            relax_to,
        ))
    }

    /// 诊断给了可填的数时取出来; 给不出 (None) 的用例不该走到这里.
    fn expect_relax_to(bound: &InfeasibleBound) -> f64 {
        bound.relax_to.expect("这一档应能试出可填的数")
    }

    /// 下限方向要顶界, 得让"高粘结煤贵、低粘结煤便宜": 最低成本解才会把 G 压到界上.
    fn cohesion_pool() -> Vec<Coal> {
        vec![
            assay_coal("高粘结贵", (0.5, 9.0, 24.0, 92.0, 18.0, 9.0), 2300.0),
            assay_coal("低粘结廉", (0.5, 9.0, 24.0, 71.0, 13.0, 9.0), 1400.0),
            assay_coal("中间", (0.5, 9.0, 24.0, 83.0, 15.0, 9.0), 1800.0),
        ]
    }

    /// 回归: Hard 界顶格时, 解后复核的容限必须与 LP 可行性复核同口径.
    ///
    /// Hard 界一旦卡住, LP 最优解**按定义**就落在界上, 只差浮点收敛那一丝. LP 用相对
    /// 判据 `FEASIBILITY_TOLERANCE × (1 + 量级)` 认下它; 解后复核原本用绝对 1e-8,
    /// 于是同一个解 LP 认、体检不认 —— `solve_once` 返回 None, 可行的合同被报成
    /// "约束冲突, LP 不可行". 计价侧在扣款那一版已经对齐过, Hard 侧漏了.
    ///
    /// 三条用例刻意各不相同, 少一条这测试就说不清覆盖到哪:
    /// - 上限 × 截断判定: 走的是 `slack` 那条比较 (判定值 11.3 本身是达标的);
    /// - 上限 × Raw 判定: Raw 下 judged 就是实测值, 卡人的是 `judged_pass` 那条;
    /// - 下限 × Raw 判定: 上面两条都只走上界分支, 下界是另一行代码.
    #[test]
    fn test_hard_check_tolerance_matches_lp_wall() {
        struct Case {
            label: &'static str,
            coals: Vec<Coal>,
            specs: Vec<Spec>,
            truncate: bool,
            indicator: &'static str,
            bound: f64,
            /// 顶的是上界还是下界.
            upper: bool,
        }

        let cases = vec![
            Case {
                label: "上限×截断: 用户线上那一单, 灰分改到 11.3",
                coals: real_case_coals(),
                specs: vec![
                    Spec::upper("A", 11.3),
                    Spec::upper("S", 1.0),
                    Spec::upper("V", 28.0),
                    Spec::lower("Y", 15.0),
                    Spec::lower("G", 85.0),
                ],
                truncate: true,
                indicator: "A",
                bound: 11.3,
                upper: true,
            },
            Case {
                label: "上限×Raw: 灰分 ≤11.46 不折档, 实测值本身就是判定值",
                coals: real_case_coals(),
                specs: vec![Spec::upper("A", 11.46)],
                truncate: false,
                indicator: "A",
                bound: 11.46,
                upper: true,
            },
            Case {
                label: "下限×Raw: 粘结 ≥73 顶在下界上",
                coals: cohesion_pool(),
                specs: vec![Spec::lower("G", 73.0)],
                truncate: false,
                indicator: "G",
                bound: 73.0,
                upper: false,
            },
        ];

        for case in cases {
            let Case {
                label,
                coals,
                specs,
                truncate,
                indicator,
                bound,
                upper,
            } = case;
            let request = BlendRequest {
                coals,
                specs,
                total_quantity: Some(3_700.0),
                truncate_decimal: truncate,
                fixed_ratios: None,
                rank_interaction: None,
                price_factor: None,
                price_robustness: None,
                shovel_tons: None,
                min_ratios: Default::default(),
            };
            let result = solve(&request);
            assert!(
                result.ok,
                "{label}: LP 认下的解不该被体检否掉: {:?}",
                result.reason
            );

            let check = result
                .indicator_check
                .iter()
                .find(|check| check.indicator == indicator)
                .unwrap_or_else(|| panic!("{label}: 应有 {indicator} 体检"));
            let slack = check.slack.expect("带界的指标应有余量");

            // 这三条用例的意义全在"解确实落在执行界外侧一丝". 哪天煤池或求解器变了,
            // 解不再顶界, 上面的 ok 断言就成了空转 —— 这里先把它拦住.
            assert!(
                slack < -1e-8,
                "{label}: 本用例须让解落在执行界外、且超出旧的绝对 1e-8 才有意义, 实得余量 {slack:e}"
            );
            assert_ne!(
                check.status,
                EvaluationStatus::Fail,
                "{label}: LP 已认可的解不应被体检判 Fail (实测 {}, 余量 {slack:e})",
                check.value
            );
            assert!(
                check.binding,
                "{label}: 顶在界上的指标必须标成 binding, 界面的谈判方向靠它"
            );

            // 放行的前提是"报到化验刻度上仍然达标" —— 不是"差得不多就算了".
            let judged = check.judged_value.expect("带界的指标应有判定值");
            let reported = (judged * 100.0).round() / 100.0;
            if upper {
                assert!(
                    reported <= bound,
                    "{label}: 报到 0.01 刻度的 {reported} 仍越过合同界 {bound}"
                );
            } else {
                assert!(
                    reported >= bound,
                    "{label}: 报到 0.01 刻度的 {reported} 仍够不到合同界 {bound}"
                );
            }
        }
    }

    /// Hard 界是硬墙: 超界 0.01 (化验一个刻度) 必须判不可行.
    ///
    /// 与上一条成对, 但**把住的不是同一道门**, 这点别记混:
    /// 上一条管"别把 LP 认下的解否掉" (解后复核那道门); 这一条管"真越界的进不来",
    /// 而 Hard 线性指标真正拦人的是 **LP 那一行** —— 它的界就是 `effective_*`,
    /// 与解后复核同一条线, 所以越界的解根本走不到复核跟前 —— 复核对线性 Hard 指标
    /// 是冗余的安全网, 不是墙. 自己动手验: 把 `ACCEPT_TOLERANCE` 临时放大四个数量级,
    /// 重跑 `measure_tolerance_headroom`, "最大绝对残差"那一行纹丝不动.
    ///
    /// 所以这条测试守的是 LP 那道墙, **不守 `ACCEPT_TOLERANCE` 的上界**: 那个常量
    /// 调松了这条也不会红. 常量的上界靠"与 LP 共用同一个定义"钉死, 不靠断言.
    /// (计价侧的同名守卫是 `test_reject_line_still_blocks_one_assay_increment`;
    /// Hard 侧一直空着, 这里补上.)
    ///
    /// 用 Raw 判定: 截断/四舍五入下合同 ≤10 本来就按 ≤10.0999 执行, 超 0.01 是合同
    /// 认可的, 那时判可行并非放水. 硬墙要在"判定规则不折档"这一口径上验.
    #[test]
    fn test_hard_bound_still_blocks_one_assay_increment() {
        let solves = |assay: (f64, f64, f64, f64, f64, f64), spec: Spec| -> bool {
            solve(&BlendRequest {
                coals: vec![assay_coal("独苗", assay, 1000.0)],
                specs: vec![spec],
                total_quantity: None,
                truncate_decimal: false,
                fixed_ratios: None,
                rank_interaction: None,
                price_factor: None,
                price_robustness: None,
                shovel_tons: None,
                min_ratios: Default::default(),
            })
            .ok
        };

        // 上界: 灰 ≤10.
        assert!(
            solves((0.5, 10.0, 24.0, 88.0, 16.0, 9.0), Spec::upper("A", 10.0)),
            "正好压合同上限应可行"
        );
        assert!(
            !solves((0.5, 10.01, 24.0, 88.0, 16.0, 9.0), Spec::upper("A", 10.0)),
            "超合同上限 0.01 (化验一个刻度) 必须判不可行"
        );

        // 下界: 粘结 ≥80. 只验上界的话, 下界那行代码的墙没人验.
        assert!(
            solves((0.5, 9.0, 24.0, 80.0, 16.0, 9.0), Spec::lower("G", 80.0)),
            "正好压合同下限应可行"
        );
        assert!(
            !solves((0.5, 9.0, 24.0, 79.99, 16.0, 9.0), Spec::lower("G", 80.0)),
            "差合同下限 0.01 (化验一个刻度) 必须判不可行"
        );
    }

    /// 用户线上那一单: 合同灰分改到多少才真解得出配方.
    ///
    /// 判定规则层面的最小值是 **11.3** —— 一位小数截断下执行界 = (floor(b×10)+1)/10 − eps,
    /// 要容下 11.3125 就需要 floor(b×10) ≥ 113 ⇒ b ≥ 11.3 (11.2 落回 11.29999 那一档).
    ///
    /// 这个数曾经是 **11.4**: 11.3 放宽之后最低成本解把灰分顶到新界上, 落在界外 1.05e-8,
    /// LP 的相对容限认、解后复核的绝对容限不认, 整单仍判不可行, 于是 relax_to 只好再让
    /// 一档. 容限口径对齐 (见 `test_hard_check_tolerance_matches_lp_wall`) 之后 11.3
    /// 真解得出来了, 期望值随之回到 11.3 —— 期望是跟着缺陷修复走的, 不是被改松的.
    ///
    /// 用户问的是"我该往合同里填几", 不是"数学下限是几", 所以这里必须给真解得出的那个数.
    #[test]
    fn test_relax_to_is_the_bound_that_actually_solves() {
        let request = request_of(
            real_case_coals(),
            vec![
                Spec::upper("A", 10.0),
                Spec::upper("S", 1.0),
                Spec::upper("V", 28.0),
                Spec::lower("Y", 15.0),
                Spec::lower("G", 85.0),
            ],
        );
        let result = solve(&request);
        let ash = &result.infeasible_bounds[0];

        let relax_to = expect_relax_to(ash);
        assert!(
            resolve_after_relaxing(&request, ash, relax_to).ok,
            "改成 relax_to={relax_to} 之后必须真的解得出配方"
        );
        assert!(
            (relax_to - 11.3).abs() < 1e-9,
            "应给真解得出的 11.3, 实得 {relax_to}"
        );

        // 判定规则层面的下限就是 11.3, 现在它真解得出来了.
        assert!(
            resolve_after_relaxing(&request, ash, 11.3).ok,
            "11.3 是判定规则算得出的下限, 容限口径对齐后必须真能解"
        );

        // 再紧一档仍然不行 —— 11.2 的执行界落回 11.29999, 容不下 11.3125.
        // 少了这条, 上面那条断言就只说明"11.3 能解", 说不明"11.3 是最紧的那一档".
        assert!(
            !resolve_after_relaxing(&request, ash, 11.2).ok,
            "11.2 的执行界是 11.29999, 够不到 11.3125, 不该能解"
        );

        // 反例钉死: 差值法给出的 11.2126 连执行界那一档都没挪动.
        let gap_based = ash.achievable - (ash.enforced - ash.required);
        assert!(
            !resolve_after_relaxing(&request, ash, gap_based).ok,
            "差值推出来的 {gap_based} 落在同一档内, 本就解不出来"
        );
    }

    /// 四舍五入判定下的反例: 放宽到 achievable 本身不够, 得跳到下一档.
    /// 合同 ≤10 在 Round(1) 下执行界是 10.04999; 煤池最低 10.06, 放宽到 10.06 后
    /// 执行界还是 10.04999 —— 档位没挪. 正解是 10.1.
    #[test]
    fn test_round_acceptance_relax_to_jumps_a_whole_step() {
        let mut ash = Spec::upper("A", 10.0);
        ash.acceptance = Some(AcceptanceRule {
            mode: AcceptanceMode::Round,
            decimals: Some(1),
            tolerance: 0.0,
        });
        let request = BlendRequest {
            coals: vec![
                assay_coal("略高灰", (0.8, 10.06, 24.0, 88.0, 16.0, 10.0), 1000.0),
                assay_coal("高灰", (0.8, 12.0, 24.0, 88.0, 16.0, 10.0), 900.0),
            ],
            specs: vec![ash],
            total_quantity: None,
            truncate_decimal: false,
            fixed_ratios: None,
            rank_interaction: None,
            price_factor: None,
            price_robustness: None,
            shovel_tons: None,
            min_ratios: Default::default(),
        };
        let result = solve(&request);

        assert!(!result.ok, "10.06 越过四舍五入执行界 10.04999");
        let bound = &result.infeasible_bounds[0];
        let relax_to = expect_relax_to(bound);
        assert!(
            (relax_to - 10.1).abs() < 1e-9,
            "应跳到下一档 10.1, 实得 {relax_to}"
        );
        assert!(
            resolve_after_relaxing(&request, bound, relax_to).ok,
            "10.1 必须真能解"
        );
        assert!(
            !resolve_after_relaxing(&request, bound, bound.achievable).ok,
            "放宽到 achievable 本身仍在同一档, 解不出来"
        );
    }

    /// 截断判定在**下限**一侧是收紧的, 且与安全余量无关.
    /// 合同 ≥14.95 一位小数截断后按 ≥15.0 执行 (ceil): 没有任何 margin, 执行界却比
    /// 合同界严. 所以"执行界为什么更紧"不能按方向猜, 只能看 margin 这个成因字段.
    #[test]
    fn test_truncate_tightens_lower_bound_without_any_margin() {
        let mut cohesion = Spec::lower("Y", 14.95);
        cohesion.acceptance = Some(AcceptanceRule {
            mode: AcceptanceMode::Truncate,
            decimals: Some(1),
            tolerance: 0.0,
        });
        let request = BlendRequest {
            coals: vec![
                assay_coal("略低胶质", (0.8, 9.0, 24.0, 88.0, 14.98, 10.0), 1000.0),
                assay_coal("更低胶质", (0.8, 9.0, 24.0, 88.0, 14.0, 10.0), 900.0),
            ],
            specs: vec![cohesion],
            total_quantity: None,
            truncate_decimal: false,
            fixed_ratios: None,
            rank_interaction: None,
            price_factor: None,
            price_robustness: None,
            shovel_tons: None,
            min_ratios: Default::default(),
        };
        let result = solve(&request);

        assert!(!result.ok, "最高 14.98 够不到截断后的 15.0");
        let bound = &result.infeasible_bounds[0];
        assert_eq!(bound.required, 14.95);
        assert_eq!(bound.enforced, 15.0, "截断把下限抬到了 15.0");
        assert_eq!(bound.margin, 0.0, "这里一点安全余量都没设");
        let relax_to = expect_relax_to(bound);
        assert!(
            (relax_to - 14.9).abs() < 1e-9,
            "要 ceil(b×10) ≤ 149, 即 b ≤ 14.9, 实得 {relax_to}"
        );
        assert!(resolve_after_relaxing(&request, bound, relax_to).ok);
    }

    /// 可行的一单不带诊断: 诊断只跑在不可行这条路上.
    #[test]
    fn test_feasible_solve_carries_no_diagnosis() {
        let result = solve(&request_of(
            real_case_coals(),
            vec![Spec::upper("A", 13.0), Spec::lower("G", 85.0)],
        ));
        assert!(result.ok, "灰 ≤13 / 粘结 ≥85 在这个煤池里可行");
        assert!(result.infeasible_bounds.is_empty());
    }
}

// ============================================================================
// 容限量级测量 (手动触发, 不进 CI)
// ============================================================================

/// `FEASIBILITY_TOLERANCE` 与 `quality::ACCEPT_TOLERANCE` 注释里记的那些数字,
/// 由本模块的 `measure_tolerance_headroom` 产出:
///
/// ```text
/// cargo test --release -- --ignored measure_tolerance_headroom --nocapture
/// ```
///
/// 为什么要能复跑, 而不是注释里记个数就算: 两个常量都是安全关键的, 余量却很薄
/// (`FEASIBILITY_TOLERANCE` 只有 1.03 倍), 煤池变宽、合同变紧、Clarabel 升级,
/// 任何一样都可能把它吃掉. 一段没法复跑的"实测"在被推翻之前与编造无法区分.
///
/// # 这个模块自己栽过三次, 都是同一个形状
///
/// 1. min 累加器的 sentinel 初值 (1.0000) 被当成实测结果报了出去;
/// 2. 出处标签印的是本轮扫到的候选值而非该行自己的界, 于是出现 "G 界=6.00" 这种
///    一看就不可能、却无从发觉的标注;
/// 3. Lower 行重建执行界时符号写反 (`value + slack` 两个方向都用), 把一条**线性**
///    G 行的量级印成 **106** —— 而 master 的 G 上限是 100.
///
/// 第三次最贵: 那个不可能的 106 当时就在输出里, 却没有被当成"工具坏了", 反而被编了
/// 一个听起来很顺的解释 (回归模型输出越出 0~100), 还围着这个解释加了一整套 ≤100
/// 的拆分代码. 解释越顺, 越不会回头查工具.
///
/// **所以规矩是: 测量产出一个不可能的值时, 第一假设永远是测量错了, 不是现实出人意料.**
///
/// 落到代码上的三条防线:
/// - 累加器一律 `Option` + 样本计数, "零样本"与"恰好测出这个数"在输出上不许长得一样
///   (见 [`Extremum::report`]), 且每条路径的每个口径都有断言兜底;
/// - 出处标签印该行自己的合同界与实测量级, 让数字能自证;
/// - 执行界不靠方向字段猜, 而是拿生产代码的 `executed_upper`/`executed_lower`
///   反过来验, 对不上就 panic (见 [`measure_row`]).
#[cfg(test)]
mod measurements {
    use super::*;
    use crate::quality::ACCEPT_TOLERANCE;

    /// 极值累加器. **不允许用可能与真实结果混淆的哨兵初始化** —— 这是上一版的教训:
    /// `f64::INFINITY` 还好认, `1.0` 这种"看着像结果"的初值会直接骗过读的人。
    struct Extremum {
        /// 取最大还是最小.
        maximize: bool,
        samples: usize,
        best: Option<f64>,
        witness: String,
    }

    impl Extremum {
        fn new(maximize: bool) -> Self {
            Self {
                maximize,
                samples: 0,
                best: None,
                witness: String::new(),
            }
        }

        fn record(&mut self, value: f64, witness: impl FnOnce() -> String) {
            if !value.is_finite() {
                return;
            }
            self.samples += 1;
            let better = match self.best {
                None => true,
                Some(current) => {
                    if self.maximize {
                        value > current
                    } else {
                        value < current
                    }
                }
            };
            if better {
                self.best = Some(value);
                self.witness = witness();
            }
        }

        /// 零样本必须**响亮地**报出来, 不能静默给个初值.
        fn report(&self, label: &str) {
            match self.best {
                Some(value) => println!(
                    "  {label}: {value:.4e}   (样本 {} 条; 出处 {})",
                    self.samples, self.witness
                ),
                None => println!("  {label}: ⚠ 该路径 0 样本 —— 没有测到, 不是测出来是 0",),
            }
        }
    }

    /// 一次求解在某条带界指标行上留下的量级.
    ///
    /// `residual` 是 `Option`: 解落在执行界内侧时**没有残差可言**, 而"量级之比"是
    /// 这一行自己的性质, 跟残差有没有无关 —— 两者的样本集不同, 分开记, 免得又出现
    /// "某个统计量其实没测到几条"却看不出来的情况.
    struct RowMeasurement {
        residual: Option<f64>,
        check_magnitude: f64,
        lp_magnitude: f64,
        /// 这一行自己的合同界 —— 不是本轮扫到的那个值. 出处要能自证, 否则会出现
        /// "G 界=6.00" 这种一看就不可能的标注.
        own_bound: f64,
    }

    /// 从公开结果里恢复按煤池顺序排列的配比.
    ///
    /// `orders` 已按 `OUTPUT_RATIO_TOLERANCE`(1e-5) 滤掉了微量煤, 所以 `Σ|aᵢxᵢ|`
    /// 会略微偏小; 31 煤池上界约 n×1e-5×max|aᵢ| ≈ 3e-3, 相对量级 ~5 是 0.06%,
    /// 对我们只取两三位有效数字的比值无影响.
    fn ratios_of(result: &BlendResult, coals: &[Coal]) -> Vec<f64> {
        coals
            .iter()
            .map(|coal| {
                result
                    .orders
                    .iter()
                    .find(|order| order.coal == coal.name)
                    .map_or(0.0, |order| order.ratio)
            })
            .collect()
    }

    /// 用**真正进 LP 的那一行**算量级, 不做手推近似: 公式经由
    /// `upper_constraint`/`lower_constraint` 编译成 LP 行.
    fn measure_row(
        result: &BlendResult,
        coals: &[Coal],
        spec: &Spec,
        truncate: bool,
    ) -> Option<RowMeasurement> {
        let indicator = spec.indicator.as_str();
        let check = result
            .indicator_check
            .iter()
            .find(|check| check.indicator == indicator)?;
        let slack = check.slack?;

        // 执行界要从 slack 反推, 而**两个方向的符号是反的**:
        // Upper 的 slack = 执行界 − 实测值, Lower 的 slack = 实测值 − 执行界.
        // 两边都写成 `value + slack` 会让 Lower 行算出 `2·实测值 − 界` —— 这个错
        // 曾经把一条线性 G 行的量级印成 106 (master 的 G 上限是 100), 而当时没被
        // 当成工具坏了, 反倒给它编了个"回归输出越界"的解释.
        //
        // 所以这里不靠方向字段猜, 而是拿生产代码算出的两条执行界**反过来验**:
        // 哪一侧重建得上就是哪一侧 (Range 两侧都在场时, slack 报的是最紧那一侧,
        // 靠这个自然区分开). 两侧都对不上 = 测量工具坏了, 立刻炸, 不要出数.
        let rule = acceptance_rule(spec, truncate);
        let upper_bound = spec
            .max
            .filter(|_| matches!(spec.direction, Direction::Upper | Direction::Range))
            .map(|maximum| executed_upper(maximum, &rule, 0.0));
        let lower_bound = spec
            .min
            .filter(|_| matches!(spec.direction, Direction::Lower | Direction::Range))
            .map(|minimum| executed_lower(minimum, &rule, 0.0));
        let fits =
            |candidate: f64, bound: f64| (candidate - bound).abs() <= 1e-9 * (1.0 + bound.abs());
        let (executed, upper) = match (
            upper_bound.filter(|bound| fits(check.value + slack, *bound)),
            lower_bound.filter(|bound| fits(check.value - slack, *bound)),
        ) {
            (Some(bound), _) => (bound, true),
            (None, Some(bound)) => (bound, false),
            (None, None) => panic!(
                "测量工具重建不出执行界: {indicator} 实测={} slack={slack:e} \
                 上界候选={upper_bound:?} 下界候选={lower_bound:?} —— 先查工具, 别信数",
                check.value
            ),
        };

        let borrowed: Vec<&Coal> = coals.iter().collect();
        let formulas = build_formulas(&borrowed);
        let formula = formulas.get(indicator)?;
        let (row, bound) = if upper {
            formula.upper_constraint(executed)
        } else {
            formula.lower_constraint(executed)
        };
        let ratios = ratios_of(result, coals);
        let lp_magnitude: f64 = row
            .iter()
            .zip(&ratios)
            .map(|(coefficient, ratio)| (coefficient * ratio).abs())
            .sum::<f64>()
            .max(bound.abs());

        Some(RowMeasurement {
            // 只有落在执行界外侧的行才有残差.
            residual: (slack < 0.0).then(|| -slack),
            check_magnitude: check.value.abs().max(executed.abs()),
            lp_magnitude,
            own_bound: check.max.or(check.min).unwrap_or(f64::NAN),
        })
    }

    struct Accumulators {
        /// residual/(1+复核量级) 的最大值 —— ACCEPT_TOLERANCE 的余量看它.
        accept_ratio: Extremum,
        /// 复核量级/LP 行量级 的最小值, 全部带界行.
        magnitude_ratio: Extremum,
        /// 同上, 但只算**落在执行界外侧**的行.
        ///
        /// 分开报是因为两者结论不同: 顶不到界的行实测值离界很远, LP 行量级
        /// `Σ|执行界−propᵢ|xᵢ` 随之变大, 比值自然跌到 1 以下 —— 但那种行的余量以
        /// "档"计, 容限差几倍毫无后果. 真正有后果的只有已经顶在界上、差一丝就被否掉
        /// 的行, 也就是这一条.
        magnitude_ratio_binding: Extremum,
        /// residual/(1+LP 行量级) 的最大值 —— FEASIBILITY_TOLERANCE 的余量看它.
        lp_ratio: Extremum,
        /// 复核侧放行量换算到指标单位的最大值 —— 与化验 0.01 分辨率对比看它.
        ///
        /// 口径: `ACCEPT_TOLERANCE × (1 + max(|实测值|,|执行界|))`.
        allowance: Extremum,
        /// LP 侧放行量换算到指标单位的最大值.
        ///
        /// 口径: `FEASIBILITY_TOLERANCE × (1 + Σ|aᵢxᵢ|)` —— 量级取的是**行系数相对
        /// 绑定值的平均绝对偏差**, 与复核侧那个"界的量级"不是一回事, 数值也差得远
        /// (灰分行 MAD ≈ 2, 而界 ≈ 11). 两个常量相等不代表两个放行量相等, 所以分开测,
        /// 各自的注释各自引用, 别互相抄.
        lp_allowance: Extremum,
        /// 最差绝对残差 (指标单位) —— 解最多能落在执行界外多远.
        residual_abs: Extremum,
    }

    impl Accumulators {
        fn new() -> Self {
            Self {
                accept_ratio: Extremum::new(true),
                magnitude_ratio: Extremum::new(false),
                magnitude_ratio_binding: Extremum::new(false),
                lp_ratio: Extremum::new(true),
                allowance: Extremum::new(true),
                lp_allowance: Extremum::new(true),
                residual_abs: Extremum::new(true),
            }
        }

        fn absorb(&mut self, tag: &str, indicator: &str, row: &RowMeasurement) {
            let witness = || {
                format!(
                    "{tag}/{indicator} 该行合同界={:.2} 实测量级={:.1}",
                    row.own_bound, row.check_magnitude
                )
            };
            // 量级之比与放行量: 每一条带界的行都算, 与有没有残差无关.
            self.magnitude_ratio.record(
                (1.0 + row.check_magnitude) / (1.0 + row.lp_magnitude),
                witness,
            );
            self.allowance
                .record(ACCEPT_TOLERANCE * (1.0 + row.check_magnitude), witness);
            self.lp_allowance
                .record(FEASIBILITY_TOLERANCE * (1.0 + row.lp_magnitude), witness);
            // 残差口径: 只有落在执行界外侧的行才进样本.
            let Some(residual) = row.residual else { return };
            self.magnitude_ratio_binding.record(
                (1.0 + row.check_magnitude) / (1.0 + row.lp_magnitude),
                witness,
            );
            self.accept_ratio
                .record(residual / (1.0 + row.check_magnitude), witness);
            self.lp_ratio
                .record(residual / (1.0 + row.lp_magnitude), witness);
            self.residual_abs.record(residual, witness);
        }

        fn report(&self, title: &str) {
            println!("\n{title}");
            self.accept_ratio
                .report("最大 residual/(1+复核量级)  [ACCEPT_TOLERANCE 余量]");
            self.magnitude_ratio
                .report("最小 复核量级/LP 行量级     [全部带界行]");
            self.magnitude_ratio_binding
                .report("  └ 仅顶界行 (有残差的)     [<1 即复核比 LP 严, 引用这一条]");
            self.lp_ratio
                .report("最大 residual/(1+LP 行量级) [FEASIBILITY_TOLERANCE 余量]");
            self.residual_abs
                .report("最大 绝对残差 (指标单位)    [解能落在执行界外多远]");
            self.allowance
                .report("最大 复核侧放行量 (指标单位)[quality::ACCEPT_TOLERANCE 引用]");
            self.lp_allowance
                .report("最大 LP 侧放行量 (指标单位) [FEASIBILITY_TOLERANCE 引用]");
        }
    }

    /// 宽煤池: master 里化验齐全的那些, 价格按"好煤贵"合成 —— 用户在煤池页填价即此形状.
    ///
    /// 只用作**测量输入**, 不断言任何 master 内容: 数据更新会让下面的数字变化,
    /// 那正是要重跑本测试、并按新结果更新常量注释的信号.
    fn wide_pool() -> Vec<Coal> {
        let Ok(master) = crate::seed::CoalMaster::load_embedded() else {
            return Vec::new();
        };
        master
            .coals
            .iter()
            .filter(|entry| entry.has_full_indicators())
            .filter_map(|entry| {
                let props = &entry.props;
                let fob = 900.0 + props["G"] * 6.0 + props["CSR"] * 5.0 - props["A"] * 25.0
                    + props["Y"] * 8.0
                    - props["S"] * 60.0;
                entry.to_coal(Some(fob.max(400.0)), Some(30.0))
            })
            .collect()
    }

    fn verified_pool() -> Vec<Coal> {
        crate::seed::CoalMaster::load_embedded().map_or_else(
            |_| Vec::new(),
            |master| {
                master
                    .verified()
                    .filter_map(|entry| entry.to_coal(None, None))
                    .collect()
            },
        )
    }

    fn default_contract() -> Vec<Spec> {
        crate::seed::CoalMaster::load_embedded()
            .map_or_else(|_| Vec::new(), |master| master.default_contract.specs)
    }

    /// 五种合同变体: 裸合同 / 安全余量 / 两位小数四舍五入 / 两位小数截断 / 上下双界.
    fn variants() -> Vec<(&'static str, Option<f64>, Option<AcceptanceMode>, bool)> {
        vec![
            ("裸合同", None, None, false),
            ("margin", Some(0.3), None, false),
            ("round2", None, Some(AcceptanceMode::Round), false),
            ("trunc2", None, Some(AcceptanceMode::Truncate), false),
            ("双界", None, None, true),
        ]
    }

    fn sweep(
        tag: &'static str,
        coals: &[Coal],
        base: &[Spec],
        step: f64,
        span: i32,
        into: &mut Accumulators,
    ) {
        if coals.is_empty() || base.is_empty() {
            return;
        }
        for (label, margin, mode, two_sided) in variants() {
            for (index, spec) in base.iter().enumerate() {
                if spec.enforcement != Enforcement::Hard {
                    continue;
                }
                let (direction, anchor) = match (spec.direction, spec.max, spec.min) {
                    (Direction::Upper, Some(maximum), _) => (Direction::Upper, maximum),
                    (Direction::Lower, _, Some(minimum)) => (Direction::Lower, minimum),
                    _ => continue,
                };
                for offset in -span..=span {
                    let candidate = anchor + f64::from(offset) * step;
                    for truncate in [false, true] {
                        let mut specs = base.to_vec();
                        match direction {
                            Direction::Upper => {
                                specs[index].max = Some(candidate);
                                if two_sided {
                                    specs[index].min = Some(candidate - 4.0);
                                    specs[index].direction = Direction::Range;
                                }
                            }
                            Direction::Lower => {
                                specs[index].min = Some(candidate);
                                if two_sided {
                                    specs[index].max = Some(candidate + 4.0);
                                    specs[index].direction = Direction::Range;
                                }
                            }
                            Direction::Range => continue,
                        }
                        for spec in &mut specs {
                            spec.margin = margin;
                            if let Some(mode) = mode {
                                spec.acceptance = Some(AcceptanceRule {
                                    mode,
                                    decimals: Some(2),
                                    tolerance: 0.0,
                                });
                            }
                        }
                        let request = BlendRequest {
                            coals: coals.to_vec(),
                            specs: specs.clone(),
                            total_quantity: Some(3_700.0),
                            truncate_decimal: truncate,
                            fixed_ratios: None,
                            rank_interaction: None,
                            price_factor: None,
                            price_robustness: None,
                            shovel_tons: None,
                            min_ratios: Default::default(),
                        };
                        let result = solve(&request);
                        if !result.ok {
                            continue;
                        }
                        for spec in specs
                            .iter()
                            .filter(|spec| spec.enabled && spec.enforcement == Enforcement::Hard)
                        {
                            if let Some(row) = measure_row(&result, coals, spec, truncate) {
                                into.absorb(&format!("{tag}·{label}"), &spec.indicator, &row);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "量级测量, 手动触发: cargo test --release -- --ignored --nocapture"]
    fn measure_tolerance_headroom() {
        println!(
            "\n常量现值: FEASIBILITY_TOLERANCE = {FEASIBILITY_TOLERANCE:e}, \
             ACCEPT_TOLERANCE = {ACCEPT_TOLERANCE:e}"
        );
        println!("化验分辨率按 0.01 计.");

        let verified = verified_pool();
        let wide = wide_pool();
        let real = super::tests::real_case_coals();
        let contract = default_contract();
        let real_contract = vec![
            Spec::upper("A", 10.0),
            Spec::upper("S", 1.0),
            Spec::upper("V", 28.0),
            Spec::lower("Y", 15.0),
            Spec::lower("G", 85.0),
        ];

        // 线性行: 产品路径上的全部 Hard 行.
        let mut linear = Accumulators::new();
        sweep("verified4", &verified, &contract, 0.01, 200, &mut linear);
        sweep("real4", &real, &real_contract, 0.01, 200, &mut linear);
        sweep("wide", &wide, &contract, 0.03, 120, &mut linear);
        linear.report("【线性行】formula_for 的加权平均 —— solve() 走的就是这条");

        println!("\n对照: 放行量 / 化验 0.01 —— 这个比值越小越安全, 它是合同界被放宽的真实幅度.");

        // 断言只管"测量确实跑到了", 不断言任何 master 内容: 全 ⚠ 零样本时测试照样绿的话,
        // 最该让人停下来的情形就漏过去了.
        for (metric, extremum) in [
            ("residual/(1+复核量级)", &linear.accept_ratio),
            ("复核量级/LP 行量级", &linear.magnitude_ratio),
            (
                "顶界行的复核量级/LP 行量级",
                &linear.magnitude_ratio_binding,
            ),
            ("residual/(1+LP 行量级)", &linear.lp_ratio),
            ("绝对残差", &linear.residual_abs),
            ("复核侧放行量", &linear.allowance),
            ("LP 侧放行量", &linear.lp_allowance),
        ] {
            assert!(
                extremum.best.is_some(),
                "线性行的 {metric} 0 样本: 测量没跑到, 不是测出来是 0"
            );
        }
    }
}
