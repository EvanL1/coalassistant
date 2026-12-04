//! 捣固 CSR 的卖出扣款以 CSR 点计。把 M40 差额直接当 CSR 点会算错最优成本。
//! 在 M40 的一维区间上用切线（下限扣款）或弦线（上限扣款）低估扣款；
//! LP 给出成本下界，而把同一配方代回原二次式就得到可行成本上界。

use super::*;
use crate::predict::{stamp_csr, STAMP_CURVATURE};

/// 每吨远低于一分钱；相等成本附近不再细分。
const COST_GAP: f64 = 1e-5;
const MAX_SUBPROBLEMS: usize = 512;

/// 中点切线低估下限不足的扣款；上限超标的扣款用端点弦线低估。
/// 区间缩为一点时就是该点的切线，用于最优解附近的边际配煤价值。
pub(super) fn append_price_row(
    problem: &mut LpProblem,
    block: &PricedBlock,
    formula: &MetricFormula,
    sign: f64,
    limit: f64,
    lo: f64,
    hi: f64,
) {
    let midpoint = (lo + hi) / 2.0;
    let slope = 2.0 * STAMP_CURVATURE * (STAMP_PEAK_M40 - midpoint);
    let mut center = stamp_csr(midpoint);
    if sign > 0.0 {
        center -= STAMP_CURVATURE * ((hi - lo) / 2.0).powi(2);
    }
    let mut row: Vec<f64> = formula
        .numerators
        .iter()
        .map(|m| sign * (center - limit + slope * (m - midpoint)))
        .collect();
    row.resize(problem.n, 0.0);
    row[block.offset..block.offset + block.rates.len()].fill(-1.0);
    problem.a_ub.push(row);
    problem.b_ub.push(0.0);
}

pub(super) fn price_limit(spec: &Spec, truncate: bool) -> Option<(f64, f64)> {
    let rule = acceptance_rule(spec, truncate);
    match spec.direction {
        Direction::Lower => Some((-1.0, executed_lower(spec.min?, &rule, 0.0))),
        Direction::Upper => Some((1.0, executed_upper(spec.max?, &rule, 0.0))),
        Direction::Range => None,
    }
}

pub(super) fn solve(
    problem: &LpProblem,
    block: &PricedBlock,
    spec: &Spec,
    formula: &MetricFormula,
    truncate: bool,
) -> Result<(Vec<f64>, f64, bool), LpFailure> {
    let penalty = spec.penalty.as_ref().ok_or(LpFailure::Infeasible)?;
    let (sign, limit) = price_limit(spec, truncate).ok_or(LpFailure::Infeasible)?;
    let lo = formula
        .numerators
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .max(stamp_m40_for_csr(0.0));
    let hi = formula
        .numerators
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .min(STAMP_PEAK_M40);
    let mut intervals = vec![(lo, hi)];
    let mut best: Option<(Vec<f64>, f64, bool)> = None;
    let mut explored = 0;
    while let Some((lo, hi)) = intervals.pop() {
        if lo > hi {
            continue;
        }
        explored += 1;
        if explored > MAX_SUBPROBLEMS {
            return Err(LpFailure::Numerical(
                "捣固 CSR 计价未收敛到目标成本精度".into(),
            ));
        }
        let mut subproblem = problem.clone();
        for (row, b) in [formula.lower_constraint(lo), formula.upper_constraint(hi)] {
            subproblem.a_ub.push(row);
            subproblem.b_ub.push(b);
        }
        let midpoint = (lo + hi) / 2.0;
        append_price_row(&mut subproblem, block, formula, sign, limit, lo, hi);

        let (mut solution, lower_cost, tightened) = match subproblem.solve() {
            Err(LpFailure::Infeasible) => continue,
            other => other?,
        };
        // 收紧约束重解的最优成本不能作原区间下界，不能用它剪枝。
        if tightened {
            return Err(LpFailure::Numerical(
                "捣固 CSR 计价子问题未能确定原区间成本下界".into(),
            ));
        }
        if best
            .as_ref()
            .is_some_and(|(_, cost, _)| lower_cost >= cost - COST_GAP)
        {
            continue;
        }
        let csr = formula
            .evaluate(&solution[..problem.ratio_count])
            .ok_or_else(|| LpFailure::Numerical("捣固 CSR 计价落在公式适用域外".into()))?;
        let mut remaining = (sign * (csr - limit)).max(0.0);
        for (index, tier) in penalty.tiers.iter().enumerate() {
            let amount = remaining.min(tier.width.unwrap_or(remaining));
            solution[block.offset + index] = amount;
            remaining -= amount;
        }
        let cost: f64 = solution.iter().zip(&problem.c).map(|(x, c)| x * c).sum();
        if best.as_ref().is_none_or(|(_, old, _)| cost < *old) {
            best = Some((solution, cost, tightened));
        }
        if best
            .as_ref()
            .is_some_and(|(_, best_cost, _)| *best_cost > lower_cost + COST_GAP)
        {
            intervals.extend([(lo, midpoint), (midpoint, hi)]);
        }
    }
    best.ok_or(LpFailure::Infeasible)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        direction: &str,
        limit: f64,
        reject: f64,
        rate: f64,
        shares: Option<&[f64; 2]>,
    ) -> BlendResult {
        let mut input = serde_json::json!({
            "coals": [
                {"name":"甲","props":{"V":20,"G":80,"Y":10},"fob":1000.0,"frt":0},
                {"name":"乙","props":{"V":20,"G":80,"Y":20},"fob":1101.248,"frt":0}
            ],
            "specs":[{"indicator":"CSR", "direction":direction, "enforcement":"Priced",
                "penalty":{"tiers":[{"width":null,"rate":rate}],"reject":reject}}],
            "truncate_decimal": false,
            "price_factor": {"market_price":1000,"adjusts":[]}
        });
        input["specs"][0][if direction == "Lower" { "min" } else { "max" }] = limit.into();
        if let Some([a, b]) = shares {
            input["fixed_ratios"] = serde_json::json!({"甲":a,"乙":b});
        }
        serde_json::from_str(&crate::solve_json(&input.to_string())).unwrap()
    }

    #[test]
    fn lower_csr_penalty_uses_true_quadratic_at_interior_optimum() {
        let result = run("Lower", 72., 40., 10., None);
        assert!(result.ok, "{:?}", result.reason);
        let x = result.recipe["乙"];
        // 在 M40=85，边际扣款下降与买煤成本上升相抵。曲线是严格凸的。
        let expected = (85. - 78.88) / 11.3;
        assert!((x - expected).abs() < 0.002, "{x} / {expected}");
        let replay = run("Lower", 72., 40., 10., Some(&[1. - x, x]));
        let cost = result.cost.unwrap();
        assert!((cost.net_per_ton - replay.cost.unwrap().net_per_ton).abs() < 1e-5);
        let strength = result.csr_stamp_estimate.unwrap();
        assert!((cost.penalty_per_ton - 10. * (72. - strength)).abs() < 1e-6);
    }

    #[test]
    fn upper_csr_penalty_and_reject_use_actual_csr_points() {
        let result = run("Upper", 55., 70., 2., None);
        assert!(result.ok, "{:?}", result.reason);
        assert!(result.recipe["甲"] > 0.99999);
        assert!(result
            .coal_values
            .iter()
            .any(|coal| coal.name == "甲" && coal.blend_value.is_some()));
        let strength = result.csr_stamp_estimate.unwrap();
        assert!((result.cost.unwrap().penalty_per_ton - 2. * (strength - 55.)).abs() < 1e-6);
    }
}
