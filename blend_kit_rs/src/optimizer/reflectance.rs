//! 按配煤质量份额近似镜质体测点份额。Rran 与标准差来自同批实测，旧商品规格不进公式。
//! 全方差分解给出 Σwᵢ[σᵢ²+(rᵢ−μ)²]。在 μ 的区间上用线性必要条件松弛，再按原式验算。

use super::*;
use std::collections::VecDeque;

pub(super) fn moments(coal: &Coal) -> Option<(f64, f64)> {
    Some((coal.get("rran")?, coal.get("petro_sd")?))
}

/// 只计算最终配方；未入配的候选煤（包括 LP 零头）不参与缺数判断。
pub(super) fn sigma(coals: &[&Coal], ratios: &[f64], grain: f64) -> Option<f64> {
    let parts = || coals.iter().zip(ratios).filter(|(_, w)| **w > grain);
    let total: f64 = parts().map(|(_, w)| w).sum();
    let mut mean = 0.0;
    for (coal, w) in parts() {
        mean += (w / total) * moments(coal)?.0;
    }
    let mut spread: f64 = 0.0;
    for (coal, w) in parts() {
        let (r, sd) = moments(coal)?;
        spread = spread.hypot((w / total).sqrt() * sd.hypot(r - mean));
    }
    (total > 0.0).then_some(spread)
}

pub(super) fn penalty(spec: &Spec, value: f64, request: &BlendRequest) -> f64 {
    let Some(terms) = &spec.penalty else {
        return 0.0;
    };
    let Some((sign, line)) = stamp_pricing::price_limit(spec, request.truncate_decimal) else {
        return 0.0;
    };
    tiered_amount(&terms.tiers, sign * (value - line))
}

type Solution = (Vec<f64>, f64, bool);
type Solve<'a> = dyn Fn(&LpProblem) -> Result<Solution, LpFailure> + 'a;

const MAX_BOXES: usize = 256;
const COST_GAP: f64 = 0.001;
pub(crate) const SEARCH_NOTE: &str = "岩相约束下已找到配方，最低成本尚未确定";

#[derive(Clone, Copy)]
struct Region {
    mean: (f64, f64),
    sd: (f64, f64),
}

impl Region {
    /// 令 c 为均值区间中点、h 为半宽。区间中每个解都有
    /// σ² ≤ Σwᵢ[σᵢ²+(rᵢ−c)²] = σ²+(μ−c)² ≤ σ²+h²。
    fn problem(self, base: &LpProblem, data: &[Option<(f64, f64)>], inner: bool) -> LpProblem {
        let mut p = base.clone();
        let (lo, hi) = self.mean;
        let center = f64::midpoint(lo, hi);
        let half = (hi - lo) / 2.0;
        let row = |f: &dyn Fn(f64, f64) -> f64| {
            data.iter()
                .map(|point| point.map_or(0.0, |(r, s)| f(r, s)))
                .collect::<Vec<_>>()
        };
        // 缺数据的分支单独求解。这里只处理全配方可算的区域。
        if data.iter().any(Option::is_none) {
            p.a_ub.push(
                data.iter()
                    .map(|point| f64::from(point.is_none()))
                    .collect(),
            );
            p.b_ub.push(0.0);
        }
        for (a, b) in [
            (row(&|r, _| lo - r), 0.0),
            (row(&|r, _| r - hi), 0.0),
            (
                row(&|r, s| s * s + (r - center).powi(2)),
                self.sd.1.powi(2) + if inner { 0.0 } else { half * half },
            ),
            (
                row(&|r, s| -(s * s + (r - center).powi(2))),
                -self.sd.0.powi(2)
                    - if inner && self.sd.0 > 0.0 {
                        half * half
                    } else {
                        0.0
                    },
            ),
        ] {
            p.a_ub.push(a);
            p.b_ub.push(b);
        }
        p
    }

    fn split(self, priced: bool) -> Option<[Self; 2]> {
        let by_sd = priced && self.sd.1 - self.sd.0 > self.mean.1 - self.mean.0;
        let (lo, hi) = if by_sd { self.sd } else { self.mean };
        let mid = f64::midpoint(lo, hi);
        if mid <= lo || mid >= hi {
            return None;
        }
        let mut children = [self; 2];
        if by_sd {
            children[0].sd.1 = mid;
            children[1].sd.0 = mid;
        } else {
            children[0].mean.1 = mid;
            children[1].mean.0 = mid;
        }
        Some(children)
    }
}

/// 检验非负行组合的证书。在 Σx=1 下，原不等式可改写为
/// Σ(aᵢ−b)xᵢ + Σaⱼdⱼ ≤ 0。若组合后各列非负，且缺测煤列严格为正，它们的份额只能为零。
/// 对偶数值只用来提议组合；每一列均须独立证明，不用“接近零”的浮点阈值。
fn certifies_zero_missing(base: &LpProblem, data: &[Option<(f64, f64)>], duals: &[f64]) -> bool {
    let multipliers = &duals[1..1 + base.a_ub.len()];
    let largest = multipliers.iter().copied().fold(0.0_f64, f64::max);
    if largest <= 0.0 || !largest.is_finite() {
        return false;
    }
    // 归一化对偶行权重后，按小分母恢复整数比例（如 1:1 或 2:3）。
    // 无法恢复并验证证书时仍返回未知；这里的精度只影响能否找到证书。
    const SCALE: f64 = (1_u128 << 64) as f64;
    (1..=32).any(|den| {
        let mut sums = vec![0_i128; base.n];
        for ((row, bound), multiplier) in base.a_ub.iter().zip(&base.b_ub).zip(multipliers) {
            let weight = (multiplier.max(0.0) / largest * f64::from(den)).round() as i128;
            if weight == 0 {
                continue;
            }
            // 乘 2^64 只移指数，系数向下、右界向上取整，保证所得各列都是保守下界。
            // 留足 i128 余量；量级太大或累加溢出就放弃这张证书。
            let rhs = (bound * SCALE).ceil();
            for (col, sum) in sums.iter_mut().enumerate() {
                let coeff = (row.get(col).copied().unwrap_or(0.0) * SCALE).floor();
                if !(coeff.abs() < i128::MAX as f64 && rhs.abs() < i128::MAX as f64) {
                    return false;
                }
                let shift = if col < base.ratio_count {
                    rhs as i128
                } else {
                    0
                };
                let Some(next) = (coeff as i128)
                    .checked_sub(shift)
                    .and_then(|v| v.checked_mul(weight))
                    .and_then(|v| sum.checked_add(v))
                else {
                    return false;
                };
                *sum = next;
            }
        }
        sums.iter().enumerate().all(|(col, sum)| {
            if col < data.len() && data[col].is_none() {
                *sum > 0
            } else {
                *sum >= 0
            }
        })
    })
}

pub(super) fn solve(
    base: &LpProblem,
    coals: &[&Coal],
    spec: &Spec,
    request: &BlendRequest,
    solve_base: &Solve<'_>,
    grain: &dyn Fn(&[f64]) -> f64,
    warnings: &mut Vec<String>,
) -> Result<Solution, LpFailure> {
    let priced = spec.enforcement == Enforcement::Priced;
    let limits = enforced_bounds(spec, request);
    let rule = acceptance_rule(spec, request.truncate_decimal);
    let evaluate = |mut candidate: Solution| {
        let ratios = &candidate.0[..base.ratio_count];
        if let Some(sd) = sigma(coals, ratios, grain(ratios)) {
            if !sd.is_finite() {
                return None;
            }
            let passes = if priced {
                within_reject(spec, sd, request.truncate_decimal)
            } else {
                check_value(sd, Some(spec), request.truncate_decimal, false).status
                    != EvaluationStatus::Fail
            };
            if !passes {
                return None;
            }
            if limits.iter().any(|(direction, _, limit)| {
                let slack = judging_allowance(sd, *limit, &rule);
                match direction {
                    Direction::Upper => sd > limit + slack,
                    Direction::Lower => sd < limit - slack,
                    Direction::Range => false,
                }
            }) {
                return None;
            }
            if priced {
                candidate.1 += penalty(spec, sd, request);
            }
        }
        Some(candidate)
    };
    let root = solve_base(base)?;
    let lower_cost = root.1;
    let mut best = evaluate(root);
    if best
        .as_ref()
        .is_some_and(|(_, cost, _)| *cost <= lower_cost + COST_GAP)
    {
        return best.ok_or(LpFailure::Infeasible);
    }
    let data: Vec<_> = coals.iter().map(|coal| moments(coal)).collect();
    let mut lo = f64::INFINITY;
    let mut hi: f64 = 0.0;
    let mut sd_max: f64 = 0.0;
    for &(r, sd) in data.iter().flatten() {
        lo = lo.min(r);
        hi = hi.max(r);
        sd_max = sd_max.max(sd);
    }
    let mut sd = (0.0_f64, sd_max.hypot((hi - lo) / 2.0));
    for &(direction, _, line) in &limits {
        match direction {
            Direction::Upper => sd.1 = sd.1.min(line),
            Direction::Lower => sd.0 = sd.0.max(line),
            Direction::Range => {}
        }
    }
    let mut unresolved = false;
    let accept = |candidate: Solution, best: &mut Option<Solution>| {
        if let Some(value) = evaluate(candidate) {
            if best.as_ref().is_none_or(|(_, cost, _)| value.1 < *cost) {
                *best = Some(value);
            }
        }
    };
    if data.iter().any(Option::is_none) {
        // 无化验分支没有可比较的岩相扣款，也没有正配比的统一下界。
        // 用其余合同允许的最大缺测份额找真实待实测配方，不靠添加求解残差掩盖超标。
        unresolved = true;
        let mut objective = vec![0.0; base.n];
        for (col, point) in data.iter().enumerate() {
            if point.is_none() {
                objective[col] = -1.0;
            }
        }
        if let Ok((_, min, duals, _)) = base.solve_with_duals(&objective) {
            unresolved = !certifies_zero_missing(base, &data, &duals);
            if unresolved && min < -OUTPUT_RATIO_TOLERANCE {
                let mut pending = base.clone();
                pending.a_ub.push(objective);
                pending.b_ub.push(min + MIN_RATIO_TOLERANCE);
                if let Ok(candidate) = solve_base(&pending) {
                    accept(candidate, &mut best);
                }
            }
        }
    }
    let mut queue = VecDeque::new();
    if lo <= hi && sd.0 <= sd.1 && sd.1.powi(2).is_finite() && hi.powi(2).is_finite() {
        queue.push_back(Region { mean: (lo, hi), sd });
    } else if !hi.powi(2).is_finite() || !sd.1.powi(2).is_finite() {
        unresolved = true;
    }
    for _ in 0..MAX_BOXES {
        let Some(region) = queue.pop_front() else {
            break;
        };
        let sub = region.problem(base, &data, false);
        let trial = match solve_base(&sub) {
            Ok(sol) => sol,
            Err(LpFailure::Infeasible) => continue,
            Err(_) => {
                unresolved = true;
                continue;
            }
        };
        let tightened = trial.2;
        let lower = trial.1
            + if priced {
                penalty(spec, region.sd.0, request).min(penalty(spec, region.sd.1, request))
            } else {
                0.0
            };
        accept(trial, &mut best);
        // 松弛最优点可能一直从界外逼近。用同一区间的充分条件探一次界内，
        // 此解只用于提供可行配方，其成本绝不用作剪枝下界。
        if best.is_none() {
            if let Ok(candidate) = solve_base(&region.problem(base, &data, true)) {
                accept(candidate, &mut best);
            }
        }
        if tightened {
            unresolved = true;
        } else if best
            .as_ref()
            .is_some_and(|(_, cost, _)| lower >= *cost - COST_GAP)
        {
            continue;
        }
        if let Some(children) = region.split(priced) {
            queue.extend(children);
        } else {
            unresolved = true;
        }
    }
    unresolved |= !queue.is_empty();
    if unresolved {
        let Some(solution) = best else {
            return Err(LpFailure::Numerical("岩相标准差约束搜索未得出结论".into()));
        };
        warnings.push(SEARCH_NOTE.into());
        return Ok(solution);
    }
    best.ok_or(LpFailure::Infeasible)
}
